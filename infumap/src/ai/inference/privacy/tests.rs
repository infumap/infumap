// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use crate::ai::inference::{CallCounts, OpenAiChatMessage, OpenAiToolCall, ToolHost, Tools, mcp};
use crate::query_configuration::PrivacyMode;
use crate::tokiort::TokioIo;
use http_body_util::{BodyExt, Full};
use hyper::{
  Request, Response,
  body::{Bytes, Incoming},
  server::conn::http1,
  service::service_fn,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

fn response(decisions: Value) -> Value {
  json!({"usage":{"prompt_tokens":531,"completion_tokens":42,"prompt_tokens_details":{"cached_tokens":522}},
    "timings":{"cache_n":522}, "choices": [{"finish_reason":"stop", "message":{
    "role":"assistant", "content":json!({"decisions":decisions}).to_string()
  }}]})
}

#[test]
fn ambiguous_or_incomplete_reviews_never_authorize_a_subset() {
  let allow = json!({"id":0, "decision":"allow", "reason":"Public filing."});
  let valid = response(json!([allow]));
  assert_eq!(parse_response(&valid, 1).unwrap()[0].decision, Action::Allow);
  let mut truncated = valid.clone();
  truncated["choices"][0]["finish_reason"] = json!("length");
  let mut tool = valid.clone();
  tool["choices"][0]["message"]["tool_calls"] = json!([{}]);
  for (value, count) in [
    (truncated, 1),
    (tool, 1),
    (valid, 2),
    (response(json!([allow, allow])), 2),
    (response(json!([{"id":2,"decision":"allow","reason":"Public"}])), 1),
    (response(json!([{"id":0,"decision":"allow","reason":""}])), 1),
    (response(json!([{"id":0,"decision":"allow","reason":"Public","extra":true}])), 1),
    (response(json!([allow, {"id":1,"decision":"deny","reason":"Private link."}])), 2),
    (response(json!([{"id":0,"decision":"maybe","reason":"Unsure"}])), 1),
    (response(json!([{"id":0,"decision":"allow"}])), 1),
  ] {
    assert!(parse_response(&value, count).is_err(), "{value}");
  }
  assert!(parse_response(&json!("not JSON"), 1).is_err());
}

#[test]
fn topic_suggestions_are_optional_and_only_for_approval() {
  for (decision, topic, expected) in [
    ("ask", "  migraine prevention  ", Some("migraine prevention")),
    ("allow", "migraine prevention", None),
    ("ask", "  ", None),
    ("ask", "health\nfinance", None),
    ("ask", "https://example.org/private", None),
    ("ask", "migraine\u{202e}prevention", None),
    ("ask", &"é".repeat(65), None),
  ] {
    let reply = response(json!([{"id":0, "decision":decision, "reason":"Review.", "suggestedTopic":topic}]));
    assert_eq!(parse_response(&reply, 1).unwrap()[0].suggested_topic.as_deref(), expected);
  }
}

#[test]
fn recorded_denials_keep_their_original_decision() {
  let recorded = json!({"callId":"old","decision":"deny","reason":"Private link.","approval":null});
  let call = serde_json::from_value::<ReviewedCall>(recorded.clone()).unwrap();
  assert_eq!(serde_json::to_value(call).unwrap(), recorded);
}

#[test]
fn old_reviews_keep_the_full_provider_reply() {
  let recorded = json!({"round":1,"durationMs":128,"request":{"model":"judge","temperature":0,
    "messages":[{"role":"system","content":"old prompt"},{"role":"user","content":"{}"}]},"httpStatus":200,
    "response":response(json!([{"id":0,"decision":"deny","reason":"Private link."}])), "error":null,
    "calls":[{"callId":"c1","decision":"deny","reason":"Private link.","approval":null}]});
  let review: PrivacyReview = serde_json::from_value(recorded.clone()).unwrap();
  let saved = serde_json::to_value(review).unwrap();
  assert_eq!(saved["request"], recorded["request"]);
  assert_eq!(saved["response"], recorded["response"]);
  assert_eq!(saved["calls"], recorded["calls"]);
  assert_eq!(saved["httpStatus"], 200);
  assert!(saved.get("usage").is_none());
}

#[derive(Default)]
struct Host {
  approve_once: Option<&'static str>,
  topics_unavailable: bool,
  suggestions: Mutex<Vec<(String, String)>>,
  reviews: Mutex<Vec<PrivacyReview>>,
}
impl ToolHost for Host {
  type Approval = ();
  async fn reviewed(&self, review: PrivacyReview) {
    self.reviews.lock().unwrap().push(review);
  }
  async fn reviewing(&self) -> InfuResult<Vec<String>> {
    if self.topics_unavailable {
      return Err("private error details".into());
    }
    Ok(vec!["ASML".into()])
  }
  fn local_read_only(&self, name: &str) -> bool {
    name == "read"
  }
  fn local_disclosure(&self, name: &str, args: &Value) -> Option<Value> {
    (name == "download").then(|| json!([{"url": args["url"]}]))
  }
  async fn authorize(
    &self,
    _: usize,
    call: &OpenAiToolCall,
    _: &Value,
    reason: Option<&str>,
    suggested_topic: Option<&str>,
  ) -> Result<(), String> {
    if let Some(topic) = suggested_topic {
      self.suggestions.lock().unwrap().push((call.id.clone(), topic.to_owned()));
    }
    match reason {
      Some(_) if self.approve_once == Some(call.id.as_str()) => Ok(()),
      Some(reason) => Err(format!("Manual approval: {reason}")),
      None => Ok(()),
    }
  }
  async fn local(&self, _: &OpenAiToolCall, _: &Value, _: ()) -> InfuResult<String> {
    Ok("local".into())
  }
  async fn started(&self, _: usize, _: &OpenAiToolCall, _: &Value) {}
  async fn finished(&self, _: usize, _: &OpenAiToolCall, _: &Value, _: &str, _: Option<u64>) {}
}

type Log = Arc<Mutex<Vec<(String, Value, Bytes)>>>;
async fn server(reply: Value) -> (String, Log) {
  server_with_efforts(reply, &[]).await
}

async fn server_with_efforts(reply: Value, efforts: &'static [&'static str]) -> (String, Log) {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  let log = Log::default();
  let requests = log.clone();
  tokio::spawn(async move {
    while let Ok((stream, _)) = listener.accept().await {
      let (requests, reply) = (requests.clone(), reply.clone());
      tokio::spawn(async move {
        let service = service_fn(move |request: Request<Incoming>| {
          let (requests, reply) = (requests.clone(), reply.clone());
          async move {
            let path = request.uri().path().to_owned();
            let authorized = request.headers().get("authorization").is_some_and(|key| key == "Bearer test-key");
            let bytes = request.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            requests.lock().unwrap().push((path.clone(), body.clone(), bytes));
            let data = match path.as_str() {
              "/direct/v1/models" => json!({"data":[{"id":"shared"}]}),
              "/direct/props" => json!({
                "model_alias":" active-model ",
                "chat_template_caps":{"reasoning_effort_levels":efforts},
                "default_generation_settings":{"n_ctx":4096,"params":{"top_p":0.75}}
              }),
              "/unnamed/props" => json!({"model_alias":"  ","model_path":"/private/model.gguf"}),
              "/mac/v1/models" => json!({"data":[{"id":"public","owned_by":"omlx"}]}),
              "/mac/v1/models/status" if authorized => {
                json!({"models":[{"id":"physical","model_alias":"public","reasoning_levels":efforts}]})
              }
              "/mac/v1/models/status" | "/private/props" => {
                return Ok(Response::builder().status(401).body(Full::new(Bytes::new())).unwrap());
              }
              "/gpu-tools" => json!({"schema_version":1,"endpoints":[{"id":"chat","path":"/llm/v1"}]}),
              "/llm/v1/models" => json!({"data":[{"id":"shared-35b","reasoning":{"supported_efforts":efforts}}]}),
              "/llm/v1/chat/completions" => reply,
              "/mcp" => json!({"result":match body["method"].as_str() {
                Some("tools/list") => json!({"tools":[{
                  "name":"web_search",
                  "annotations":{"readOnlyHint":true},
                  "inputSchema":{"type":"object","properties":{
                    "query":{"type":"string"},
                    "maxResults":{"type":"integer","minimum":1,"maximum":30}
                  },"required":["query"]}
                }]}),
                Some("tools/call") => json!({"content":[{"type":"text","text":"public result"}]}),
                _ => json!({}),
              }}),
              _ => json!({"error": "wrong endpoint"}),
            };
            Ok::<_, hyper::Error>(
              Response::builder()
                .header("content-type", "application/json")
                .body(Full::new(Bytes::from(data.to_string())))
                .unwrap(),
            )
          }
        });
        let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).await;
      });
    }
  });
  (url, log)
}

fn call(id: &str, name: &str, arguments: Value) -> OpenAiToolCall {
  serde_json::from_value(json!({"id":id, "function":{"name":name,"arguments":arguments}})).unwrap()
}

#[tokio::test]
async fn direct_llama_discovery_preserves_url_prefix_and_reads_props() {
  use crate::ai::inference::backend::*;
  let (url, log) = server_with_efforts(Value::Null, &["off", "low", "high"]).await;
  let config = Config::builder()
    .add_source(config::File::from_str(
      &format!(
        r#"[[chat_providers]]
id = "local"
url = "{url}/direct/v1/chat/completions"
trusted = true
adapter = "llama_cpp"
"#
      ),
      config::FileFormat::Toml,
    ))
    .build()
    .unwrap();
  let catalog = serde_json::to_value(chat_backends(&config).await).unwrap();
  let model = &catalog["backends"][0]["models"][0];
  assert_eq!(model["name"], "shared");
  assert_eq!(model["reasoningEfforts"], json!(["none", "low", "high"]));
  assert_eq!(model["generationDefaults"], json!({"topP":0.75}));
  assert_eq!(model["defaultEffort"], "high");
  let selected = serde_json::from_value(catalog["defaultConfiguration"]["model"].clone()).unwrap();
  let endpoint = resolve_validated_chat_endpoint(&config, &selected, PrivacyMode::Guarded).await.unwrap();
  assert_eq!(endpoint.reasoning, ChatReasoning::Effort("high"));
  assert_eq!(endpoint.context_length, Some(4096));
  assert_eq!(log.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn fixed_llama_model_reads_only_props_and_keeps_its_request_id() {
  use crate::ai::inference::backend::*;
  let (url, log) = server_with_efforts(Value::Null, &["low", "high", "max"]).await;
  let config = |path: &str, options: &str| {
    Config::builder()
      .add_source(config::File::from_str(
        &format!(
          r#"[[chat_providers]]
id = "local"
url = "{url}/{path}/v1"
trusted = true
adapter = "llama_cpp"
discover_models = false
{options}
"#
        ),
        config::FileFormat::Toml,
      ))
      .build()
      .unwrap()
  };
  let cfg = config("direct", "");
  let catalog = serde_json::to_value(chat_backends(&cfg).await).unwrap();
  let model = &catalog["backends"][0]["models"][0];
  assert_eq!(model["id"], "default");
  assert_eq!(model["name"], "active-model");
  assert_eq!(model["reasoningEfforts"], json!(["low", "high", "max"]));
  assert_eq!(model["generationDefaults"], json!({"topP":0.75}));
  let selected = serde_json::from_value(catalog["defaultConfiguration"]["model"].clone()).unwrap();
  let endpoint = resolve_validated_chat_endpoint(&cfg, &selected, PrivacyMode::Guarded).await.unwrap();
  assert_eq!(endpoint.model, "default");
  assert_eq!(endpoint.reasoning, ChatReasoning::Effort("high"));
  assert_eq!(endpoint.context_length, Some(4096));
  assert_eq!(log.lock().unwrap().len(), 1);
  // Opening the picker again refreshes the active template behind the same ID.
  chat_backends(&cfg).await;
  assert_eq!(log.lock().unwrap().len(), 2);

  let alias = config("direct", "model_name = \"stable\"");
  let catalog = serde_json::to_value(chat_backends(&alias).await).unwrap();
  let model = &catalog["backends"][0]["models"][0];
  assert_eq!(model["id"], "stable");
  assert_eq!(model["name"], "stable");
  assert_eq!(model["reasoningEfforts"], json!(["low", "high", "max"]));
  assert_eq!(model["contextLength"], 4096);

  for path in ["unnamed", "private"] {
    let fallback = config(path, "");
    let catalog = serde_json::to_value(chat_backends(&fallback).await).unwrap();
    let model = &catalog["backends"][0]["models"][0];
    assert_eq!(model["id"], "default");
    assert_eq!(model["name"], "Server default");
    assert_eq!(model["reasoningEfforts"], json!([]));
    assert!(model["generationParameters"].as_array().unwrap().contains(&json!("temperature")));
  }
  let requests = log.lock().unwrap();
  let paths: Vec<_> = requests.iter().map(|(path, _, _)| path.as_str()).collect();
  assert_eq!(paths, ["/direct/props", "/direct/props", "/direct/props", "/unnamed/props", "/private/props"]);
}

#[tokio::test]
async fn omlx_uses_the_provider_key_for_status_and_keeps_models_when_status_is_private() {
  use crate::ai::inference::backend::*;
  let (url, _) = server_with_efforts(Value::Null, &["off", "low", "high"]).await;
  let config = Config::builder()
    .add_source(config::File::from_str(
      &format!(
        r#"chat_providers = [
          {{ id = "with-key", url = "{url}/mac/v1", adapter = "omlx", api_key = "test-key" }},
          {{ id = "without-key", url = "{url}/mac/v1", adapter = "omlx" }},
        ]"#
      ),
      config::FileFormat::Toml,
    ))
    .build()
    .unwrap();
  let catalog = serde_json::to_value(chat_backends(&config).await).unwrap();
  let with_key = &catalog["backends"][0]["models"][0];
  let without_key = &catalog["backends"][1]["models"][0];
  assert_eq!(with_key["reasoningEfforts"], json!(["none", "low", "high"]));
  assert_eq!(with_key["defaultEffort"], "high");
  assert_eq!(without_key["reasoningEfforts"], json!([]));
  assert!(without_key["generationParameters"].as_array().unwrap().contains(&json!("temperature")));
}

#[tokio::test]
async fn shared_gpu_model_has_separate_chat_work_and_review_efforts() {
  use crate::ai::inference::{backend::*, chat_completion_payload};
  let (url, _) = server_with_efforts(Value::Null, &["none", "low", "high", "xhigh"]).await;
  let config = Config::builder().set_override("gpu_tools_url", url).unwrap().build().unwrap();
  let catalog = serde_json::to_value(chat_backends(&config).await).unwrap();
  let model = &catalog["backends"][0]["models"][0];
  assert_eq!(model["reasoningEfforts"], json!(["none", "low", "high", "xhigh"]));
  assert_eq!(model["defaultEffort"], "high");
  let mut selected: ChatModelSelection =
    serde_json::from_value(catalog["defaultConfiguration"]["model"].clone()).unwrap();
  assert_eq!(selected.reasoning_effort, None);
  let payload =
    |endpoint: &ChatEndpoint| serde_json::to_value(chat_completion_payload(endpoint, &[], &[], None)).unwrap();
  let work = resolve_chat_endpoint(&config, &selected, PrivacyMode::Guarded).await.unwrap();
  assert!(payload(&work).get("reasoning_effort").is_none());
  assert!(payload(&work).get("chat_template_kwargs").is_none());
  assert_eq!(judge_endpoint(&config).await.unwrap().reasoning, ChatReasoning::Effort("low"));
  for (choice, effective) in [(None, "high"), (Some("low"), "low"), (Some("none"), "none"), (Some("xhigh"), "xhigh")] {
    selected.reasoning_effort = choice.map(str::to_owned);
    let endpoint = resolve_validated_chat_endpoint(&config, &selected, PrivacyMode::Guarded).await.unwrap();
    let request = payload(&endpoint);
    assert_eq!(request["reasoning_effort"], effective);
    assert_eq!(request["chat_template_kwargs"]["enable_thinking"], effective != "none");
  }
  selected.reasoning_effort = Some("medium".into());
  assert!(resolve_validated_chat_endpoint(&config, &selected, PrivacyMode::Guarded).await.is_err());
}

#[tokio::test]
async fn gpu_chat_keeps_server_default_when_high_is_missing() {
  use crate::ai::inference::backend::*;
  let (url, _) = server_with_efforts(Value::Null, &["none", "low"]).await;
  let config = Config::builder().set_override("gpu_tools_url", url).unwrap().build().unwrap();
  let catalog = serde_json::to_value(chat_backends(&config).await).unwrap();
  assert!(catalog["backends"][0]["models"][0].get("defaultEffort").is_none());
  let selected = serde_json::from_value(catalog["defaultConfiguration"]["model"].clone()).unwrap();
  let endpoint = resolve_validated_chat_endpoint(&config, &selected, PrivacyMode::Guarded).await.unwrap();
  assert_eq!(endpoint.reasoning, ChatReasoning::ModelDefault);
}

#[tokio::test]
async fn independent_work_skips_review_but_still_needs_mandatory_approval() {
  let (url, log) = server(Value::Null).await;
  let endpoint = format!("{url}/mcp");
  let servers = json!([
    {"id":"trusted","url":endpoint,"external_requests":false,"require_approval":true},
    {"id":"external","url":endpoint,"require_approval":true},
    {"id":"automatic","url":endpoint}
  ]);
  let cfg = Config::builder().set_override("chat_tool_servers", servers.to_string()).unwrap().build().unwrap();
  let ids = ["trusted".into(), "external".into(), "automatic".into()];
  let (specs, targets) = mcp::mapped_tools_for_capabilities(&cfg, &ids, &[]).await.unwrap();
  let mut tools = Tools {
    config: &cfg,
    targets: &targets,
    host: Host::default(),
    privacy: None,
    mode: "work",
    review_context: ReviewContext::default(),
  };
  let calls = [
    call("a", &specs[0].function.name, json!({"query":"trusted"})),
    call("b", &specs[1].function.name, json!({"query":"external"})),
    call("c", &specs[2].function.name, json!({"query":"automatic"})),
  ];
  let counts = CallCounts::default();
  let replies = tools.execute_round(&calls, 1, &counts, "r", "work", &[]).await.unwrap();
  for reply in &replies[..2] {
    assert!(reply.content.as_deref().unwrap().contains("server requires approval"));
  }
  assert_eq!(replies[2].content.as_deref(), Some("public result"));
  assert!(tools.host.reviews.lock().unwrap().is_empty());
  assert_eq!(counts.total("web_search"), 1);
  let log = log.lock().unwrap();
  let mut sent = log.iter().filter(|(_, body, _)| body["method"] == "tools/call");
  assert_eq!(sent.next().unwrap().1["params"]["arguments"]["query"], "automatic");
  assert!(sent.next().is_none());
}

#[tokio::test]
async fn one_isolated_review_per_round_applies_each_decision_to_the_right_call() {
  let mut reply = response(json!([
    {"id":3,"decision":"allow","reason":"Public."},
    {"id":2,"decision":"ask","reason":"Sensitive topic.","suggestedTopic":"migraine prevention"},
    {"id":0,"decision":"allow","reason":"Public filing."},
    {"id":1,"decision":"ask","reason":"Private link."}
  ]));
  // A long, separate thought can exceed the old response limit. Only the JSON verdict is authoritative.
  reply["choices"][0]["message"]["reasoning_content"] = json!("x".repeat(150_000));
  let (url, log) = server(reply).await;
  let cfg = Config::builder()
    .add_source(config::File::from_str(
      &format!(
        r#"
gpu_tools_url = "{url}"
[[chat_providers]]
id = "gpu_tools"
url = "{url}/override"
adapter = "openai_compatible"
api_key = "private-credential"
[[chat_tool_servers]]
id = "review_search"
url = "{url}/mcp"
[[chat_tool_servers]]
id = "review_mandatory"
url = "{url}/mcp"
require_approval = true
"#
      ),
      config::FileFormat::Toml,
    ))
    .build()
    .unwrap();
  let (specs, targets) =
    mcp::mapped_tools_for_capabilities(&cfg, &["review_search".into(), "review_mandatory".into()], &[]).await.unwrap();
  let search = &specs[0].function;
  // Other MCP servers may advertise their own optional arguments, even for web_search.
  assert_eq!(search.parameters["properties"]["maxResults"]["maximum"], 30);
  let mut tools = Tools {
    config: &cfg,
    targets: &targets,
    host: Host::default(),
    privacy: Some(PrivacyMode::Guarded),
    mode: "chat",
    review_context: ReviewContext {
      user_instruction: "Research ASML".into(),
      has_attachments: true,
      has_prior_turns: true,
      ..Default::default()
    },
  };
  let calls = [
    call("a", &search.name, json!({"query":"ASML"})),
    call("b", "read", json!({"local":"local-only"})),
    call("c", "download", json!({"url":"https://example.test/private","text":"local-only"})),
    call("d", &search.name, json!({"query":"health", "maxResults":3})),
    call("e", &specs[1].function.name, json!({"query":"public"})),
  ];
  let mut previous = OpenAiChatMessage::text("assistant", "original-answer".into());
  previous.reasoning_content = Some("private-thinking".into());
  previous.tool_calls = Some(vec![call("old", "infumap_search", json!({"text":"sensitive-input"}))]);
  let history = [previous, OpenAiChatMessage::tool("old".into(), "private-document".into())];
  let counts = CallCounts::default();
  let replies = tools.execute_round(&calls, 1, &counts, "r", "other-model", &history).await.unwrap();
  let text = |i: usize| replies[i].content.as_deref().unwrap();
  assert_eq!(*tools.host.suggestions.lock().unwrap(), [("d".to_owned(), "migraine prevention".to_owned())]);
  assert_eq!(text(0), "public result");
  assert_eq!(text(1), "local");
  assert_eq!(text(2), "Manual approval: Private link.");
  assert!(text(3).contains("Manual approval: Sensitive topic."));
  assert!(text(4).contains("server requires approval"));
  assert_eq!(counts.total("web_search"), 1);
  let log = log.lock().unwrap();
  assert!(!log.iter().any(|(path, ..)| path.starts_with("/override")));
  let reviews = log.iter().filter(|(path, ..)| path.ends_with("completions")).collect::<Vec<_>>();
  assert_eq!(reviews.len(), 1);
  let body = &reviews[0].1;
  let traces = tools.host.reviews.lock().unwrap();
  assert_eq!(traces.len(), 1);
  let trace = &traces[0];
  // The stored request must reproduce even the whitespace and escaping inside both messages.
  let saved = serde_json::to_vec(trace).unwrap();
  let restored: PrivacyReview = serde_json::from_slice(&saved).unwrap();
  let raw: Value = serde_json::from_slice(&saved).unwrap();
  assert_eq!(&raw["request"], body);
  assert_eq!(body["temperature"], 0);
  assert!(body.get("max_tokens").is_none());
  assert_eq!(body["reasoning_effort"], "low");
  assert_eq!(body["chat_template_kwargs"]["enable_thinking"], true);
  assert_eq!(serde_json::to_vec(restored.request.as_ref().unwrap()).unwrap(), reviews[0].2);
  for key in ["usage", "response", "error", "httpStatus"] {
    assert!(raw.get(key).is_none(), "{key}");
  }
  // The provider returned decisions out of order. Only the decisions in request order are needed.
  assert_eq!(trace.calls.iter().map(|c| &*c.call_id).collect::<Vec<_>>(), ["a", "c", "d", "e"]);
  assert_eq!(trace.calls[0].reason, "Public filing.");
  assert_eq!(trace.calls[1].decision, RecordedAction::Ask);
  assert_eq!(trace.calls[1].approval, Some(ReviewApproval::Required));
  assert_eq!(trace.calls[2].approval, Some(ReviewApproval::Required));
  assert_eq!(trace.calls[3].approval, Some(ReviewApproval::Required));
  assert_eq!(body["model"], "shared-35b");
  assert_eq!(body["messages"].as_array().unwrap().len(), 2);
  assert!(body.get("tools").is_none());
  for secret in
    ["original-answer", "private-thinking", "sensitive-input", "private-document", "local-only", "private-credential"]
  {
    assert!(!body.to_string().contains(secret));
  }
  let input: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
  assert_eq!(input["context"]["userInstruction"], "Research ASML");
  assert!(input["context"].get("privacyPreferences").is_none());
  assert_eq!(input["context"]["authorizedTopics"], json!(["ASML"]));
  assert_eq!(input["earlierTools"], json!(["infumap_search"]));
  assert_eq!(input["requests"].as_array().unwrap().len(), 4);
  let first = &input["requests"][0];
  assert_eq!(first["destination"], "review_search");
  assert_eq!(first["tool"], "web_search");
  assert_eq!(first["arguments"], json!({"query":"ASML"}));
  assert_eq!(input["requests"][2]["arguments"], json!({"query":"health","maxResults":3}));
  let sent = log.iter().filter(|(_, body, _)| body["method"] == "tools/call").collect::<Vec<_>>();
  assert_eq!(sent.len(), 1);
  assert_eq!(sent[0].1["params"]["arguments"], first["arguments"]);
}

#[tokio::test]
async fn approval_of_one_flagged_download_does_not_authorize_its_batch() {
  let (url, _) = server(response(json!([
    {"id":0,"decision":"ask","reason":"Private link."},
    {"id":1,"decision":"ask","reason":"Private link."}
  ])))
  .await;
  let cfg = Config::builder().set_override("gpu_tools_url", url).unwrap().build().unwrap();
  let mut tools = Tools {
    config: &cfg,
    targets: &HashMap::new(),
    host: Host { approve_once: Some("second"), ..Default::default() },
    privacy: Some(PrivacyMode::Guarded),
    mode: "chat",
    review_context: ReviewContext::default(),
  };
  let calls = [
    call("first", "download", json!({"url":"https://example.test/one"})),
    call("second", "download", json!({"url":"https://example.test/two"})),
  ];
  let replies = tools.execute_round(&calls, 1, &CallCounts::default(), "r", "chat", &[]).await.unwrap();
  assert_eq!(replies[0].content.as_deref(), Some("Manual approval: Private link."));
  assert_eq!(replies[1].content.as_deref(), Some("local"));
}

#[tokio::test]
async fn incomplete_batch_requires_manual_review_for_every_disclosure() {
  let (url, log) = server(response(json!([
    {"id":0,"decision":"allow","reason":"Public."}
  ])))
  .await;
  let config = Config::builder().set_override("gpu_tools_url", url).unwrap().build().unwrap();
  let mut tools = Tools {
    config: &config,
    targets: &HashMap::new(),
    host: Host::default(),
    privacy: Some(PrivacyMode::Guarded),
    mode: "chat",
    review_context: ReviewContext::default(),
  };
  let calls = [
    call("one", "download", json!({"url":"https://example.test/one"})),
    call("two", "download", json!({"url":"https://example.test/two"})),
  ];
  let counts = CallCounts::default();
  let replies = tools.execute_round(&calls, 1, &counts, "r", "chat", &[]).await.unwrap();
  assert_eq!(replies.len(), 2);
  for reply in replies {
    assert!(reply.content.unwrap().contains("Manual approval: GPU tools could not complete a valid privacy review."));
  }
  log.lock().unwrap().clear();
  // Never use the previous round's topic permissions or send an unreviewed call on a read error.
  tools.host.topics_unavailable = true;
  let replies = tools.execute_round(&calls, 2, &counts, "r", "chat", &[]).await.unwrap();
  for reply in replies {
    assert_eq!(reply.content.unwrap(), "Manual approval: Could not load topic permissions.");
  }
  tools.execute_round(&[call("three", "read", json!({}))], 2, &counts, "r", "chat", &[]).await.unwrap();
  for (mode, expected) in
    [(Some(PrivacyMode::Private), "Private mode blocks"), (Some(PrivacyMode::Unrestricted), "local"), (None, "local")]
  {
    tools.privacy = mode;
    let replies = tools.execute_round(&calls, 3, &counts, "r", "chat", &[]).await.unwrap();
    assert!(replies.iter().all(|reply| reply.content.as_ref().unwrap().contains(expected)));
  }
  assert!(log.lock().unwrap().is_empty());
  let traces = tools.host.reviews.lock().unwrap();
  assert_eq!(traces.len(), 2);
  let failure = serde_json::to_value(&traces[0]).unwrap();
  assert!(failure["error"].is_string());
  assert_eq!(failure["request"]["temperature"], 0);
  assert_eq!(failure["request"]["messages"][0]["content"], SYSTEM);
  assert_eq!(failure["httpStatus"], 200);
  assert_eq!(failure["response"]["timings"]["cache_n"], 522);
  assert!(failure["response"]["choices"][0]["message"]["content"].is_string());
  assert!(traces[0].calls.iter().all(|call| call.decision == RecordedAction::Ask));
  assert!(tools.host.suggestions.lock().unwrap().is_empty());
  assert!(traces[1].request.is_none() && traces[1].response.is_none());
  assert!(!serde_json::to_string(&traces[1]).unwrap().contains("private error details"));
}

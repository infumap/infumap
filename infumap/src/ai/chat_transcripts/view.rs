// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Read-only projection for Open text file. Work from the original fields so
//! viewing a chat never upgrades historical settings or rebuilds message text.

use infusdk::util::infu::InfuResult;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, VecDeque};

type Fields = Map<String, Value>;

#[derive(Serialize)]
struct Chat {
  version: u64,
  #[serde(flatten)]
  header: Fields,
  turns: Vec<Turn>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Turn {
  request_id: String,
  started_at: Value,
  user: User,
  settings: Value,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  messages: Vec<Fields>,
  rounds: Vec<Round>,
  #[serde(flatten)]
  end: Option<Fields>,
  #[serde(skip_serializing_if = "Option::is_none")]
  ended_at: Option<Value>,
}

#[derive(Serialize)]
struct User {
  text: Value,
  #[serde(skip_serializing_if = "Option::is_none")]
  content: Option<Value>,
  #[serde(flatten)]
  details: Fields,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Round {
  number: u64,
  request: Fields,
  #[serde(skip_serializing_if = "Option::is_none")]
  response: Option<Reply>,
  #[serde(skip_serializing_if = "Option::is_none")]
  privacy_review: Option<Fields>,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  tool_calls: Vec<Call>,
  #[serde(skip)]
  message_count: usize,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  messages: Vec<Fields>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
  #[serde(skip_serializing_if = "Option::is_none")]
  role: Option<Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  reasoning_content: Option<Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  content: Option<Value>,
  #[serde(flatten)]
  details: Fields,
}

#[derive(Serialize)]
struct Call {
  id: String,
  name: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  arguments: Option<Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  result: Option<String>,
  #[serde(flatten)]
  details: Fields,
}

fn object(value: Value) -> InfuResult<Fields> {
  match value {
    Value::Object(fields) => Ok(fields),
    _ => Err("Expected an object.".into()),
  }
}

fn take(fields: &mut Fields, key: &str) -> InfuResult<Value> {
  fields.remove(key).ok_or_else(|| format!("Missing {key}.").into())
}

fn string(fields: &mut Fields, key: &str) -> InfuResult<String> {
  match take(fields, key)? {
    Value::String(text) => Ok(text),
    _ => Err(format!("Invalid {key}.").into()),
  }
}

fn number(fields: &mut Fields, key: &str) -> InfuResult<u64> {
  take(fields, key)?.as_u64().ok_or_else(|| format!("Invalid {key}.").into())
}

fn list(fields: &mut Fields, key: &str) -> InfuResult<Vec<Value>> {
  match fields.remove(key) {
    Some(Value::Array(values)) => Ok(values),
    None => Ok(vec![]),
    _ => Err(format!("Invalid {key}.").into()),
  }
}

// Never overwrite a recorded field when folding two records together.
fn merge(fields: &mut Fields, more: Fields) -> InfuResult<()> {
  for (key, value) in more {
    if fields.insert(key, value).is_some() {
      return Err("Conflicting transcript fields.".into());
    }
  }
  Ok(())
}

impl Round {
  fn reply(&mut self, mut response: Fields) -> InfuResult<()> {
    if self.response.is_some() || number(&mut response, "number")? != self.number {
      return Err("Reply does not match its request.".into());
    }
    if let Some(message) = response.remove("message") {
      let mut message = object(message)?;
      for call in list(&mut message, "toolCalls")? {
        let mut details = object(call)?;
        let mut function = object(take(&mut details, "function")?)?;
        let id = string(&mut details, "id")?;
        if self.tool_calls.iter().any(|call| call.id == id) {
          return Err("Ambiguous tool call ID within a round.".into());
        }
        let name = string(&mut function, "name")?;
        let arguments = function.remove("arguments");
        if !function.is_empty() {
          details.insert("function".into(), Value::Object(function));
        }
        self.tool_calls.push(Call { id, name, arguments, result: None, details });
      }
      merge(&mut response, message)?;
    }
    self.response = Some(Reply {
      role: response.remove("role"),
      reasoning_content: response.remove("reasoningContent"),
      content: response.remove("content"),
      details: response,
    });
    Ok(())
  }

  fn message(&mut self, mut record: Fields) -> InfuResult<()> {
    if self.response.is_none() {
      return Err("Message before a model reply.".into());
    }
    let mut message = object(take(&mut record, "message")?)?;
    let position = self.message_count;
    self.message_count += 1;
    let role = message.get("role").and_then(Value::as_str).ok_or("Missing message role.")?;
    if role != "tool" {
      merge(&mut message, record)?;
      self.messages.push(message);
      return Ok(());
    }
    let id = string(&mut message, "toolCallId")?;
    let (index, call) = self
      .tool_calls
      .iter_mut()
      .enumerate()
      .find(|(_, c)| c.id == id && c.result.is_none())
      .ok_or("Unmatched tool result.")?;
    // Usually the model's call order is also the result order. Preserve exceptions,
    // including messages the server inserted between results.
    if index != position {
      call.details.insert("resultMessageIndex".into(), position.into());
    }
    message.remove("role");
    // Even a JSON response is text in the model's history. Parsing it again would lose its original formatting.
    call.result = Some(string(&mut message, "content")?);
    merge(&mut call.details, record)?;
    merge(&mut call.details, message)?;
    Ok(())
  }
}

impl Turn {
  fn new(mut fields: Fields) -> InfuResult<Self> {
    let request_id = string(&mut fields, "requestId")?;
    let started_at = take(&mut fields, "startedAt")?;
    let settings = take(&mut fields, "settings")?;
    let text = take(&mut fields, "text")?;
    let content = fields.remove("content").filter(|content| *content != text);
    Ok(Self {
      request_id,
      started_at,
      user: User { text, content, details: fields },
      settings,
      messages: vec![],
      rounds: vec![],
      end: None,
      ended_at: None,
    })
  }

  fn append(&mut self, kind: &str, mut fields: Fields) -> InfuResult<()> {
    if self.end.is_some() || string(&mut fields, "requestId")? != self.request_id {
      return Err("Record does not belong to the open turn.".into());
    }
    match kind {
      "request" => {
        let number = number(&mut fields, "number")?;
        if number != self.rounds.len() as u64 + 1 {
          return Err("Unexpected model request number.".into());
        }
        self.rounds.push(Round { number, request: fields, ..Default::default() });
      }
      "response" => self.rounds.last_mut().ok_or("Reply without a request.")?.reply(fields)?,
      "message" if self.rounds.is_empty() => {
        let mut message = object(take(&mut fields, "message")?)?;
        if message.get("role").and_then(Value::as_str) != Some("user") {
          return Err("Only user messages can precede the first request.".into());
        }
        merge(&mut message, fields)?;
        self.messages.push(message);
      }
      "message" => self.rounds.last_mut().ok_or("Message without a request.")?.message(fields)?,
      "end" => self.finish(fields)?,
      _ => return Err("Unknown transcript record.".into()),
    }
    Ok(())
  }

  fn finish(&mut self, mut end: Fields) -> InfuResult<()> {
    if ["startedAt", "user", "settings", "messages", "rounds"].iter().any(|key| end.contains_key(*key)) {
      return Err("Conflicting turn fields.".into());
    }
    for review in list(&mut end, "privacyReviews")? {
      let mut review = object(review)?;
      let number = number(&mut review, "round")?;
      // Older reviews and failed replies can contain usage. Keep the request exactly as recorded.
      review.remove("usage");
      if let Some(Value::Object(response)) = review.get_mut("response") {
        response.remove("usage");
      }
      let round = self.rounds.iter_mut().find(|r| r.number == number).ok_or("Unmatched privacy review.")?;
      if round.privacy_review.replace(review).is_some() {
        return Err("Duplicate privacy review.".into());
      }
    }
    // Activity is saved in round order, but a model may reuse call IDs across rounds.
    let mut activity = HashMap::<_, VecDeque<_>>::new();
    for annotation in list(&mut end, "toolCalls")? {
      let mut fields = object(annotation)?;
      let key = (string(&mut fields, "callId")?, string(&mut fields, "name")?);
      activity.entry(key).or_default().push_back(fields);
    }
    for call in self.rounds.iter_mut().flat_map(|r| &mut r.tool_calls) {
      let key = (call.id.clone(), call.name.clone());
      if let Some(mut fields) = activity.get_mut(&key).and_then(VecDeque::pop_front) {
        // A preview can repeat an entire fetched page. Keep it only if the tool message is missing.
        if call.result.is_some() {
          fields.remove("resultPreview");
        }
        if let Some(arguments) = fields.remove("arguments")
          && call.arguments.as_ref() != Some(&arguments)
        {
          // Activity can include parsed or overridden arguments. Keep the exact
          // model output too, including whitespace in stringified arguments.
          if let Some(original) = call.arguments.replace(arguments) {
            fields.insert("modelArguments".into(), original);
          }
        }
        merge(&mut call.details, fields)?;
      }
    }
    if activity.values().any(|queue| !queue.is_empty()) {
      return Err("Unmatched tool activity.".into());
    }
    self.ended_at = end.remove("endedAt");
    self.end = Some(end);
    Ok(())
  }
}

pub(crate) fn format(bytes: &[u8]) -> InfuResult<Vec<u8>> {
  let mut lines = bytes.split(|b| *b == b'\n').filter(|line| !line.iter().all(u8::is_ascii_whitespace));
  let mut header = serde_json::from_slice::<Fields>(lines.next().ok_or("Empty transcript.")?)?;
  if string(&mut header, "type")? != "header" || header.contains_key("turns") {
    return Err("Missing transcript header.".into());
  }
  let mut chat = Chat { version: number(&mut header, "version")?, header, turns: vec![] };
  for line in lines {
    let mut fields = serde_json::from_slice::<Fields>(line)?;
    let kind = string(&mut fields, "type")?;
    if kind == "user" {
      chat.turns.push(Turn::new(fields)?);
    } else {
      chat.turns.last_mut().ok_or("Record without a turn.")?.append(&kind, fields)?;
    }
  }
  // Flattening historical fields must never produce duplicate JSON keys.
  for call in chat.turns.iter().flat_map(|t| &t.rounds).flat_map(|r| &r.tool_calls) {
    if ["id", "name", "arguments", "result"].iter().any(|key| call.details.contains_key(*key)) {
      return Err("Conflicting tool call fields.".into());
    }
  }
  let mut json = serde_json::to_vec_pretty(&chat)?;
  json.push(b'\n');
  Ok(json)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tool_results_and_activity_stay_with_their_round() {
    let bytes = br#"{"type":"header","version":6}
{"type":"user","requestId":"r","startedAt":1,"text":"go","content":"context\ngo","settings":{"appliedProfile":{"configuration":{"old":true}}}}
{"type":"request","requestId":"r","number":1}
{"type":"response","requestId":"r","number":1,"message":{"toolCalls":[{"id":"a","function":{"name":"search","arguments":"{\"q\": \"x\"}"}},{"id":"b","function":{"name":"write"}}]}}
{"type":"message","requestId":"r","message":{"role":"tool","toolCallId":"b","content":"done"},"made":["page"]}
{"type":"message","requestId":"r","message":{"role":"tool","toolCallId":"a","content":"{\"hits\":2}"}}
{"type":"message","requestId":"r","message":{"role":"system","content":"reminder"}}
{"type":"request","requestId":"r","number":2}
{"type":"response","requestId":"r","number":2,"message":{"toolCalls":[{"id":"a","function":{"name":"search"}}]}}
{"type":"message","requestId":"r","message":{"role":"tool","toolCallId":"a","content":"{ \"hits\": 3 }"}}
{"type":"end","requestId":"r","outcome":"completed","endedAt":5,"toolCalls":[{"callId":"a","name":"search","arguments":{"q":"x"},"durationMs":1,"resultPreview":{"hits":2}},{"callId":"a","name":"search","durationMs":2,"resultPreview":"short preview"}]}"#;
    let view: Value = serde_json::from_slice(&format(bytes).unwrap()).unwrap();
    let turn = &view["turns"][0];
    assert_eq!(turn["settings"]["appliedProfile"]["configuration"]["old"], true);
    assert_eq!(turn["user"]["content"], "context\ngo");
    let rounds = &turn["rounds"];
    let calls = &rounds[0]["toolCalls"];
    assert_eq!(calls[0]["arguments"]["q"], "x");
    assert_eq!(calls[0]["modelArguments"], r#"{"q": "x"}"#);
    assert_eq!(calls[0]["durationMs"], 1);
    assert!(calls[0].get("resultPreview").is_none());
    assert_eq!(calls[0]["result"], r#"{"hits":2}"#);
    assert_eq!(calls[0]["resultMessageIndex"], 1);
    assert!(calls[1].get("resultPreview").is_none());
    assert_eq!(calls[1]["result"], "done");
    assert_eq!(calls[1]["made"][0], "page");
    assert_eq!(rounds[0]["messages"][0]["content"], "reminder");
    assert_eq!(rounds[1]["toolCalls"][0]["durationMs"], 2);
    assert!(rounds[1]["toolCalls"][0].get("resultPreview").is_none());
    assert_eq!(rounds[1]["toolCalls"][0]["result"], r#"{ "hits": 3 }"#);
    assert!(turn.get("toolCalls").is_none());
  }

  #[test]
  fn an_empty_result_is_distinct_from_an_unrecorded_result() {
    let records = br#"{"type":"header","version":7}
{"type":"user","requestId":"r","startedAt":1,"text":"go","settings":{}}
{"type":"request","requestId":"r","number":1}
{"type":"response","requestId":"r","number":1,"message":{"toolCalls":[{"id":"a","function":{"name":"first"}},{"id":"b","function":{"name":"second"}}]}}
{"type":"message","requestId":"r","message":{"role":"tool","toolCallId":"a","content":""}}
{"type":"end","requestId":"r","outcome":"cancelled","toolCalls":[{"callId":"a","name":"first","resultPreview":"empty"},{"callId":"b","name":"second","resultPreview":{"count":2}}]}"#;
    let view: Value = serde_json::from_slice(&format(records).unwrap()).unwrap();
    let calls = &view["turns"][0]["rounds"][0]["toolCalls"];
    assert_eq!(calls[0]["result"], "");
    assert!(calls[0].get("resultPreview").is_none());
    assert!(calls[1].get("result").is_none());
    assert_eq!(calls[1]["resultPreview"]["count"], 2);
  }

  #[test]
  fn review_view_keeps_the_original_request_and_omits_usage() {
    let records = br#"{"type":"header","version":7}
{"type":"user","requestId":"r","startedAt":1,"text":"go","settings":{}}
{"type":"request","requestId":"r","number":1,"params":{"temperature":0.7}}
{"type":"end","requestId":"r","privacyReviews":[{"round":1,"usage":{"inputTokens":31},"request":{"temperature":0.2,"reasoning_effort":"low","messages":[{"role":"system","content":"original prompt"}]},"response":{"usage":{"prompt_tokens":31},"error":"failed"}}]}"#;
    let view: Value = serde_json::from_slice(&format(records).unwrap()).unwrap();
    let round = &view["turns"][0]["rounds"][0];
    assert_eq!(round["request"]["params"]["temperature"], 0.7);
    let review = &round["privacyReview"];
    assert!(review.get("usage").is_none());
    assert_eq!(review["request"]["temperature"], 0.2);
    assert_eq!(review["request"]["reasoning_effort"], "low");
    assert_eq!(review["request"]["messages"][0]["content"], "original prompt");
    assert_eq!(review["response"], serde_json::json!({"error":"failed"}));
  }

  #[test]
  fn rejects_records_that_cannot_be_matched() {
    let prefix = r#"{"type":"header","version":7}
{"type":"user","requestId":"r","startedAt":1,"text":"go","settings":{}}
{"type":"request","requestId":"r","number":1}
{"type":"response","requestId":"r","number":1,"message":{"role":"assistant"}}
"#;
    assert!(format(prefix.as_bytes()).is_ok());
    for record in [
      r#"{"type":"end","requestId":"other"}"#,
      r#"{"type":"unknown","requestId":"r"}"#,
      r#"{"type":"message","requestId":"r","message":{"role":"tool","toolCallId":"missing","content":"x"}}"#,
      r#"{"type":"end","requestId":"r","privacyReviews":[{"round":2}]}"#,
      r#"{"type":"end","requestId":"r","toolCalls":[{"callId":"missing","name":"search"}]}"#,
    ] {
      assert!(format(format!("{prefix}{record}").as_bytes()).is_err(), "{record}");
    }
  }
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use crate::query_configuration::{QueryConfiguration, ScopeRef};
use infusdk::util::uid::new_uid;
use std::path::Path;

use crate::ai::inference::backend::ChatAdapter;
use crate::ai::model_activity::{ActivityToolCall, ActivityToolCallStatus};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

async fn try_lock_transcript(dir: &str, owner: &Uid, id: &Uid) -> InfuResult<Option<LockedTranscript>> {
  ChatFile::local(dir, owner, id)?.try_edit(None).await
}

async fn read_transcript(dir: &str, owner: &Uid, id: &Uid) -> InfuResult<Option<Transcript>> {
  ChatFile::local(dir, owner, id)?.read().await
}

struct TempDir(PathBuf);

impl Drop for TempDir {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

struct Fixture {
  dir: TempDir,
  user_id: Uid,
  query_item_id: Uid,
}

impl Fixture {
  fn new() -> Self {
    let dir = TempDir(std::env::temp_dir().join(format!("infumap-transcript-test-{}", new_uid())));
    Fixture { dir, user_id: new_uid(), query_item_id: new_uid() }
  }

  fn data_dir(&self) -> &str {
    self.dir.0.to_str().unwrap()
  }

  fn path(&self) -> PathBuf {
    transcript_path(self.data_dir(), &self.user_id, &self.query_item_id).unwrap()
  }

  async fn lock(&self) -> LockedTranscript {
    try_lock_transcript(self.data_dir(), &self.user_id, &self.query_item_id).await.unwrap().unwrap()
  }

  async fn read(&self) -> Option<Transcript> {
    read_transcript(self.data_dir(), &self.user_id, &self.query_item_id).await.unwrap()
  }

  async fn create(&self) -> LockedTranscript {
    let mut locked = self.lock().await;
    locked.create(1, None).await.unwrap();
    locked
  }
}

fn settings() -> TurnSettings {
  TurnSettings {
    configuration: QueryConfiguration {
      scope: crate::query_configuration::ScopeRef::Everything,
      model: None,
      capabilities: vec![],
      privacy_mode: crate::query_configuration::PrivacyMode::Guarded,
    },
    scope_item_ids: vec![],
    applied_profile: None,
  }
}

fn user(request_id: &str, text: &str) -> UserRecord {
  user_with(request_id, text, vec![])
}

fn user_with(request_id: &str, text: &str, attachments: Vec<ChatAttachment>) -> UserRecord {
  UserRecord::new(request_id.to_owned(), 10, text.to_owned(), attachments, settings(), None)
}

fn attachment(title: &str, text: &str) -> ChatAttachment {
  ChatAttachment {
    id: new_uid(),
    item_id: None,
    attached_by_user: true,
    title: title.to_owned(),
    mime_type: "text/plain".to_owned(),
    size_bytes: text.len(),
    text: text.to_owned(),
  }
}

fn message(role: &str, content: &str) -> ChatHistoryMessage {
  ChatHistoryMessage {
    role: role.to_owned(),
    content: Some(content.to_owned()),
    reasoning_content: None,
    tool_call_id: None,
    tool_calls: None,
  }
}

fn request(request_id: &str, number: usize, messages: usize) -> RequestRecord {
  RequestRecord {
    request_id: request_id.to_owned(),
    number,
    provider: "p".to_owned(),
    adapter: Some(ChatAdapter::OpenaiCompatible),
    messages,
    tools: false,
    params: serde_json::json!({ "model": "m", "stream": true }),
    started_at: 10,
  }
}

#[test]
fn historical_openai_request_records_use_the_compatible_adapter() {
  let mut record = serde_json::to_value(request("r", 1, 1)).unwrap();
  assert_eq!(record["adapter"], "openai_compatible");
  record["adapter"] = serde_json::json!("openai");
  let restored: RequestRecord = serde_json::from_value(record).unwrap();
  assert_eq!(restored.adapter, Some(ChatAdapter::OpenaiCompatible));
}

fn response(request_id: &str, number: usize, message: ChatHistoryMessage, partial: bool) -> ResponseRecord {
  ResponseRecord {
    request_id: request_id.to_owned(),
    number,
    ended_at: 15,
    info: None,
    message: Some(message),
    partial,
    error: None,
  }
}

fn end(request_id: &str, outcome: TurnOutcome) -> EndRecord {
  EndRecord {
    request_id: request_id.to_owned(),
    outcome,
    ended_at: 20,
    error: if outcome == TurnOutcome::Error { Some("backend failed".to_owned()) } else { None },
    context_tokens: None,
    tool_calls: vec![],
    privacy_reviews: vec![],
  }
}

/// Records a turn's messages as a run would: a request and its reply for each model message, the others as added
/// messages, then the end.
async fn finish_turn(
  locked: &mut LockedTranscript,
  request_id: &str,
  outcome: TurnOutcome,
  messages: Vec<ChatHistoryMessage>,
) {
  let mut number = 0;
  for message in messages {
    if message.role == "assistant" {
      number += 1;
      locked.append_request(request(request_id, number, 2)).await.unwrap();
      locked.append_response(response(request_id, number, message, false)).await.unwrap();
    } else {
      locked.append_message(MessageRecord { request_id: request_id.to_owned(), message, made: vec![] }).await.unwrap();
    }
  }
  locked.append_end(end(request_id, outcome)).await.unwrap();
}

fn history_json(transcript: &Transcript) -> Value {
  serde_json::to_value(transcript.history()).unwrap()
}

/// Appends bytes directly, as a failed or foreign write would. Synchronous, so the bytes are in the file when this
/// returns: a dropped tokio file finishes its last write in the background.
fn append_raw(path: &Path, bytes: &[u8]) {
  use std::io::Write as _;
  std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(bytes).unwrap();
}

async fn file_len(path: &Path) -> u64 {
  fs::metadata(path).await.unwrap().len()
}

#[tokio::test]
async fn a_same_length_edit_with_the_same_revision_invalidates_the_snapshot() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "answer one")]).await;
  drop(locked);
  let file = ChatFile::local(f.data_dir(), &f.user_id, &f.query_item_id).unwrap();
  let before = file.snapshot_for_request("next").await.unwrap().unwrap();
  let original = fs::read_to_string(&file.path).await.unwrap();
  fs::write(&file.path, original.replace("answer one", "answer two")).await.unwrap();
  let locked = file.try_edit(Some(before)).await.unwrap().unwrap();
  assert_eq!(locked.transcript().unwrap().turns[0].assistant_text().as_deref(), Some("answer two"));
}

#[tokio::test]
async fn round_trip() {
  let f = Fixture::new();
  assert!(f.read().await.is_none());
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "answer one")]).await;
  locked.append_user(user("r2", "second")).await.unwrap();
  finish_turn(&mut locked, "r2", TurnOutcome::Error, vec![]).await;
  drop(locked);

  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.header.query_item_id, f.query_item_id);
  assert_eq!(transcript.revision(), 2);
  assert_eq!(transcript.turns[1].user.text, "second");
  assert_eq!(transcript.turn_status(0, false), TurnStatus::Completed);
  assert_eq!(transcript.turn_status(1, false), TurnStatus::Error);
  assert_eq!(transcript.turns[0].assistant_text().as_deref(), Some("answer one"));
  assert_eq!(transcript.turns[1].end.as_ref().unwrap().error.as_deref(), Some("backend failed"));
}

#[tokio::test]
async fn reconstruction_uses_the_adapter_recorded_for_each_request() {
  let f = Fixture::new();
  let mut locked = f.lock().await;
  locked
    .create(
      1,
      Some(ChatSetup {
        system_prompt: "original prompt".into(),
        tools: vec![],
        tool_targets: BTreeMap::new(),
        scope: ScopeRef::Everything,
        scope_item_ids: vec![],
        capabilities: vec![],
      }),
    )
    .await
    .unwrap();
  locked.append_user(user("r1", "first")).await.unwrap();
  let mut assistant = message("assistant", "answer");
  assistant.reasoning_content = Some("reasoning".into());
  locked.append_request(request("r1", 1, 2)).await.unwrap();
  locked.append_response(response("r1", 1, assistant, false)).await.unwrap();
  locked
    .append_message(MessageRecord { request_id: "r1".into(), message: message("system", "reminder"), made: vec![] })
    .await
    .unwrap();
  let mut second = request("r1", 2, 4);
  second.adapter = Some(ChatAdapter::LlamaCpp);
  second.params =
    serde_json::json!({"model":"local","stream":true,"reasoning_effort":"none","repeat_penalty":1.1,"max_tokens":20});
  locked.append_request(second).await.unwrap();
  locked.append_response(response("r1", 2, message("assistant", "done"), false)).await.unwrap();
  locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
  // Older versions skipped errors. Appending a new turn must not change the recorded follow-up.
  locked.append_user(user("old", "skipped")).await.unwrap();
  locked.append_end(end("old", TurnOutcome::Error)).await.unwrap();
  locked.append(TranscriptRecord::User(user("r2", "follow-up"))).await.unwrap();
  let mut next = request("r2", 1, 6);
  next.adapter = Some(ChatAdapter::Openrouter);
  next.params = serde_json::json!({"model":"hosted","stream":true,"reasoning":{"effort":"low","exclude":false}});
  locked.append_request(next).await.unwrap();
  locked.append_end(end("r2", TurnOutcome::Error)).await.unwrap();
  locked.append_user(user("r3", "continue")).await.unwrap();
  locked.append_request(request("r3", 1, 8)).await.unwrap();
  drop(locked);

  let transcript = f.read().await.unwrap();
  let local = transcript.rebuild_request("r1", 2).unwrap();
  assert_eq!(local.messages.len(), 4);
  assert_eq!(local.messages[2].reasoning_content.as_deref(), Some("reasoning"));
  assert_eq!(local.messages[3].role, "user");
  assert_eq!(local.reasoning_effort.as_deref(), Some("none"));
  assert_eq!(local.generation["repeat_penalty"], 1.1);
  assert_eq!(serde_json::to_value(&local).unwrap()["max_tokens"], 20);
  let info = serde_json::to_value(transcript.turns[0].rounds()).unwrap();
  assert_eq!(info[1]["info"]["generation"], serde_json::json!({"repetitionPenalty":1.1,"maxTokens":20}));
  let hosted = transcript.rebuild_request("r2", 1).unwrap();
  assert_eq!(hosted.messages.len(), 6);
  assert!(hosted.messages[2].reasoning_content.is_none());
  assert_eq!(hosted.messages[3].role, "system");
  assert_eq!(hosted.reasoning.unwrap().effort.as_deref(), Some("low"));
  assert_eq!(hosted.messages[5].content.as_deref(), Some("follow-up"));
  let resumed = transcript.rebuild_request("r3", 1).unwrap();
  assert_eq!(resumed.messages[5].content.as_deref(), Some("follow-up"));
  assert_eq!(resumed.messages[6].role, "assistant");
  assert_eq!(resumed.messages[7].content.as_deref(), Some("continue"));
}

#[tokio::test]
async fn missing_adapter_prevents_exact_replay_but_preserves_history() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  let mut original = request("r1", 1, 2);
  original.adapter = None;
  locked.append_request(original).await.unwrap();
  locked.append_response(response("r1", 1, message("assistant", "answer"), false)).await.unwrap();
  locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
  drop(locked);

  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.history().len(), 2);
  let error = transcript.rebuild_request("r1", 1).err().unwrap();
  assert!(error.message().contains("no recorded adapter"));
}

/// The activity shown for a turn comes from its requests and replies, with the tool calls' display details from
/// its end. A reply cut short is shown, marked incomplete, but is not history.
#[tokio::test]
async fn rounds_come_from_requests_and_replies() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  let mut calling = message("assistant", "");
  calling.content = None;
  calling.reasoning_content = Some("thinking".to_owned());
  calling.tool_calls = Some(vec![crate::ai::inference::OpenAiToolCall {
    id: "c1".to_owned(),
    tool_type: "function".to_owned(),
    function: crate::ai::inference::OpenAiToolCallFunction {
      name: "search".to_owned(),
      arguments: serde_json::json!({ "query": "x" }),
    },
  }]);
  locked.append_request(request("r1", 1, 2)).await.unwrap();
  locked.append_response(response("r1", 1, calling, false)).await.unwrap();
  // Interrupting before the result is saved must not display a successful call.
  let before_result = f.read().await.unwrap().turns[0].rounds();
  assert_eq!(before_result[0].tool_calls[0].status, ActivityToolCallStatus::Running);
  locked
    .append_message(MessageRecord {
      request_id: "r1".to_owned(),
      message: ChatHistoryMessage { tool_call_id: Some("c1".into()), ..message("tool", "full search results") },
      made: vec![],
    })
    .await
    .unwrap();
  locked.append_request(request("r1", 2, 4)).await.unwrap();
  let after_result = f.read().await.unwrap().turns[0].rounds();
  assert_eq!(after_result[0].tool_calls[0].status, ActivityToolCallStatus::Complete);
  locked.append_response(response("r1", 2, message("assistant", "half an ans"), true)).await.unwrap();
  let mut ended = end("r1", TurnOutcome::Cancelled);
  ended.privacy_reviews.push(crate::ai::inference::PrivacyReview {
    round: 1,
    request: Some(serde_json::json!({"model":"private-reviewer"})),
    ..Default::default()
  });
  ended.tool_calls = vec![ActivityToolCall {
    call_id: "c1".to_owned(),
    name: "search".to_owned(),
    source: None,
    status: ActivityToolCallStatus::Complete,
    summary: Some("3 results".to_owned()),
    arguments: Some(serde_json::json!({ "query": "x" })),
    query: None,
    url: None,
    duration_ms: Some(12),
    result_preview: Some(serde_json::json!({"count":3})),
    preview: None,
  }];
  locked.append_end(ended).await.unwrap();
  let json = view::format(&locked.bytes().await.unwrap()).unwrap();
  let view: Value = serde_json::from_slice(&json).unwrap();
  let displayed = &view["turns"][0]["rounds"];
  assert_eq!(displayed[0]["privacyReview"]["request"]["model"], "private-reviewer");
  assert_eq!(displayed[0]["response"]["reasoningContent"], "thinking");
  let call = &displayed[0]["toolCalls"][0];
  assert_eq!(call["arguments"]["query"], "x");
  assert_eq!(call["durationMs"], 12);
  assert!(call.get("resultPreview").is_none());
  assert_eq!(call["result"], "full search results");
  assert_eq!(displayed[1]["response"]["partial"], true);
  assert_eq!(displayed[1]["response"]["content"], "half an ans");
  drop(locked);

  let turn = &f.read().await.unwrap().turns[0];
  let rounds = turn.rounds();
  assert_eq!(rounds.len(), 2);
  assert_eq!(rounds[0].privacy_review.as_ref().unwrap().request.as_ref().unwrap()["model"], "private-reviewer");
  assert!(rounds[1].privacy_review.is_none());
  assert!(!serde_json::to_string(&turn.added_messages()).unwrap().contains("private-reviewer"));
  let historical = rounds[0].info.as_ref().unwrap();
  assert_eq!(historical.model, "m");
  assert_eq!(historical.duration_ms, Some(5));
  assert!(historical.prefill_tps.is_none());
  assert_eq!(rounds[0].reasoning, "thinking");
  assert!(rounds[0].complete);
  assert_eq!(rounds[0].tool_calls[0].duration_ms, Some(12));
  assert_eq!(rounds[1].answer, "half an ans");
  assert!(!rounds[1].complete);
  assert_eq!(turn.added_messages().len(), 2, "the partial reply is not history");
  assert_eq!(turn.added_messages()[1].content.as_deref(), Some("full search results"));
  assert!(turn.assistant_text().is_none());
}

#[tokio::test]
async fn tool_results_and_previews_are_scoped_to_the_round() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r", "help")).await.unwrap();
  let mut ended = end("r", TurnOutcome::Completed);
  for (number, topic, text) in [(1, "items", "# Items\n\n  Example\n"), (2, "tables", "Table guide")] {
    let call = crate::ai::inference::OpenAiToolCall {
      id: "same".into(),
      tool_type: "function".into(),
      function: crate::ai::inference::OpenAiToolCallFunction {
        name: "infumap_help".into(),
        arguments: serde_json::json!({"topic":topic}),
      },
    };
    let mut activity = ActivityToolCall::from_call(&call);
    // Previously a refusal could leave an annotation without the arguments saved in the model reply.
    activity.arguments = if number == 1 { None } else { Some(serde_json::json!({"topic":"override"})) };
    activity.result_preview = Some(call.function.arguments.clone());
    ended.tool_calls.push(activity);
    let mut reply = message("assistant", "");
    reply.tool_calls = Some(vec![call]);
    locked.append_request(request("r", number, number * 2)).await.unwrap();
    locked.append_response(response("r", number, reply, false)).await.unwrap();
    locked
      .append_message(MessageRecord {
        request_id: "r".into(),
        message: ChatHistoryMessage { tool_call_id: Some("same".into()), ..message("tool", text) },
        made: vec![],
      })
      .await
      .unwrap();
  }
  locked.append_end(ended).await.unwrap();
  let turn = &locked.transcript().unwrap().turns[0];
  assert_eq!(turn.tool_result(1, "same"), Some("# Items\n\n  Example\n"));
  assert_eq!(turn.tool_result(2, "same"), Some("Table guide"));
  assert_eq!(turn.tool_result(3, "same"), None);
  assert_eq!(turn.tool_result(2, "other"), None);
  let rounds = turn.rounds();
  assert_eq!(rounds[0].tool_calls[0].arguments, Some(serde_json::json!({"topic":"items"})));
  assert_eq!(rounds[1].tool_calls[0].arguments, Some(serde_json::json!({"topic":"override"})));
  assert_eq!(rounds[1].tool_calls[0].result_preview.as_ref().unwrap()["topic"], "tables");
  let view: Value = serde_json::from_slice(&view::format(&locked.bytes().await.unwrap()).unwrap()).unwrap();
  let displayed = &view["turns"][0]["rounds"];
  assert_eq!(displayed[0]["toolCalls"][0]["result"], "# Items\n\n  Example\n");
  assert_eq!(displayed[1]["toolCalls"][0]["result"], "Table guide");
}

#[tokio::test]
async fn consecutive_errors_keep_whole_tool_rounds_without_dangling_calls_or_partial_answers() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  let call = |id: &str| crate::ai::inference::OpenAiToolCall {
    id: id.to_owned(),
    tool_type: "function".to_owned(),
    function: crate::ai::inference::OpenAiToolCallFunction {
      name: "search".to_owned(),
      arguments: serde_json::json!({}),
    },
  };
  let result = |id: &str, text: &str| ChatHistoryMessage { tool_call_id: Some(id.to_owned()), ..message("tool", text) };
  locked.append_user(user("r1", "original")).await.unwrap();
  let mut first = message("assistant", "looking");
  first.tool_calls = Some(vec![call("a"), call("b")]);
  let mut unfinished = message("assistant", "unfinished");
  unfinished.tool_calls = Some(vec![call("c"), call("d")]);
  finish_turn(
    &mut locked,
    "r1",
    TurnOutcome::Error,
    vec![
      first,
      result("a", "one"),
      result("b", "two"),
      message("system", "reminder"),
      unfinished,
      result("c", "orphan"),
    ],
  )
  .await;
  locked.append_user(user("r2", "try again")).await.unwrap();
  locked.append_request(request("r2", 1, 8)).await.unwrap();
  locked.append_response(response("r2", 1, message("assistant", "partial"), true)).await.unwrap();
  locked.append_end(end("r2", TurnOutcome::Error)).await.unwrap();
  drop(locked);

  let transcript = f.read().await.unwrap();
  let history = transcript.history();
  let contents = history.iter().map(|m| m.content.as_deref().unwrap()).collect::<Vec<_>>();
  assert_eq!(&contents[..5], &["original", "looking", "one", "two", "reminder"]);
  assert_eq!(history.len(), 8);
  assert_eq!(history[5].role, "assistant");
  assert_eq!(contents[6], "try again");
  assert_eq!(history[7].role, "assistant");
  assert_eq!(contents[5], contents[7]);
  assert!(!history_json(&transcript).to_string().contains("backend failed"));
}

#[tokio::test]
async fn history_skips_cancelled_turns() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  let r1 = vec![message("assistant", "calling"), message("tool", "result"), message("assistant", "answer one")];
  finish_turn(&mut locked, "r1", TurnOutcome::Completed, r1).await;
  locked.append_user(user("r2", "cancelled question")).await.unwrap();
  finish_turn(&mut locked, "r2", TurnOutcome::Cancelled, vec![]).await;
  locked.append_user(user("r3", "third")).await.unwrap();
  finish_turn(&mut locked, "r3", TurnOutcome::Completed, vec![message("assistant", "answer three")]).await;
  drop(locked);

  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.revision(), 3);
  assert_eq!(transcript.turn_status(1, false), TurnStatus::Cancelled);
  assert_eq!(
    history_json(&transcript),
    serde_json::json!([
      { "role": "user", "content": "first" },
      { "role": "assistant", "content": "calling" },
      { "role": "tool", "content": "result" },
      { "role": "assistant", "content": "answer one" },
      { "role": "user", "content": "third" },
      { "role": "assistant", "content": "answer three" },
    ])
  );
}

#[tokio::test]
async fn attachments_are_kept_and_sent_before_the_text() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  let first = user_with(
    "r1",
    "summarize these",
    vec![attachment("Pasted \"text\"", "line one\nline two\n"), attachment("Notes.md", "# Notes")],
  );
  let first_ids = first.attachments.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
  locked.append_user(first).await.unwrap();
  finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "summary")]).await;
  locked.append_user(user_with("r2", "", vec![attachment("Pasted text", "never sent")])).await.unwrap();
  finish_turn(&mut locked, "r2", TurnOutcome::Cancelled, vec![]).await;
  locked.append_user(user_with("r3", "", vec![attachment("Pasted text", "just this")])).await.unwrap();
  finish_turn(&mut locked, "r3", TurnOutcome::Completed, vec![message("assistant", "ok")]).await;
  drop(locked);

  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.revision(), 3);
  let attachments = &transcript.turns[0].user.attachments;
  assert_eq!(attachments.iter().map(|a| a.id.clone()).collect::<Vec<_>>(), first_ids);
  assert_eq!(attachments[0].text, "line one\nline two\n");
  assert_eq!(attachments[1].size_bytes, 7);
  assert!(transcript.has_attachment(&first_ids[1]));
  assert!(!transcript.has_attachment(&new_uid()));
  assert_eq!(
    history_json(&transcript),
    serde_json::json!([
      {
        "role": "user",
        "content": "<attachment name=\"Pasted 'text'\">\nline one\nline two\n</attachment>\n\n\
          <attachment name=\"Notes.md\">\n# Notes\n</attachment>\n\nsummarize these",
      },
      { "role": "assistant", "content": "summary" },
      { "role": "user", "content": "<attachment name=\"Pasted text\">\njust this\n</attachment>" },
      { "role": "assistant", "content": "ok" },
    ])
  );
}

/// The message is stored as sent, and each attachment's text is a span of it rather than a second copy.
#[test]
fn a_user_record_stores_its_message_once() {
  let mut skill = attachment("/review", "Check the diff.");
  skill.mime_type = INLINE_SKILL_SNAPSHOT_MIME_TYPE.to_owned();
  let user = user_with("r1", "use /review", vec![attachment("notes", "unique attached words"), skill]);
  let line = record_line(&TranscriptRecord::User(user.clone())).unwrap();
  assert_eq!(line.matches("unique attached words").count(), 1);
  let TranscriptRecord::User(read) = serde_json::from_str::<TranscriptRecord>(&line).unwrap() else {
    panic!("expected a user record");
  };
  assert_eq!(read.model_content(), user.model_content());
  assert!(read.model_content().starts_with("The user selected these skill instructions for this message:"));
  assert_eq!(read.attachments[0].text, "unique attached words");
  assert_eq!(read.attachments[1].text, "Check the diff.");

  let line = record_line(&TranscriptRecord::User(self::user("r2", "q"))).unwrap();
  assert!(!line.contains("attachments"));
  assert!(!line.contains("scopeItemIds"));
}

/// The page a message was sent from is named just before its text, kept with the record, and absent from records
/// made before it was sent, which read as they were.
#[test]
fn a_user_record_names_the_page_it_was_sent_from() {
  let page = new_uid();
  let sent_from = SentFrom { item_id: page.clone(), title: "Trip [2026]".to_owned() };
  let user = UserRecord::new(
    "r1".to_owned(),
    10,
    "summarize this".to_owned(),
    vec![attachment("notes", "attached words")],
    settings(),
    Some(sent_from.clone()),
  );
  let line = format!("The user sent this message from the page [Trip \\[2026\\]](infumap://{page}).");
  assert!(
    user.model_content().ends_with(&format!("</attachment>\n\n{line}\n\nsummarize this")),
    "{}",
    user.model_content()
  );
  let stored = record_line(&TranscriptRecord::User(user.clone())).unwrap();
  let TranscriptRecord::User(read) = serde_json::from_str::<TranscriptRecord>(&stored).unwrap() else {
    panic!("expected a user record");
  };
  assert_eq!(read.sent_from, Some(sent_from));
  assert_eq!(read.model_content(), user.model_content());
  assert_eq!(read.attachments[0].text, "attached words");

  let earlier = record_line(&TranscriptRecord::User(self::user("r2", "q"))).unwrap();
  assert!(!earlier.contains("sentFrom"));
  let TranscriptRecord::User(read) = serde_json::from_str::<TranscriptRecord>(&earlier).unwrap() else {
    panic!("expected a user record");
  };
  assert_eq!((read.sent_from.as_ref(), read.model_content()), (None, "q".to_owned()));
}

/// A chat is given the pages its messages were sent from, the items the user attached and the pages its write calls
/// made, in every turn; not text, and not items the server attached from a scope of chosen items.
#[tokio::test]
async fn the_chat_is_given_what_the_user_gave_and_what_it_made() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  let (sent_from, dropped, from_scope, made) = (new_uid(), new_uid(), new_uid(), new_uid());
  let mut item = attachment("dropped", "text");
  item.item_id = Some(dropped.clone());
  let mut scope_item = attachment("scope item", "text");
  (scope_item.item_id, scope_item.attached_by_user) = (Some(from_scope.clone()), false);
  let first = UserRecord::new(
    "r1".to_owned(),
    10,
    "q1".to_owned(),
    vec![item, scope_item, attachment("pasted", "text")],
    settings(),
    Some(SentFrom { item_id: sent_from.clone(), title: "Trip".to_owned() }),
  );
  locked.append_user(first).await.unwrap();
  let message = message("tool", "Added 1 item");
  locked
    .append_message(MessageRecord { request_id: "r1".to_owned(), message, made: vec![made.clone()] })
    .await
    .unwrap();
  locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
  locked.append_user(user("r2", "q2")).await.unwrap();
  assert_eq!(locked.transcript().unwrap().granted_ids(), HashSet::from([sent_from, dropped, made]));
}

#[tokio::test]
async fn compact_turns_append_to_older_profiles_without_rewriting_history() {
  for version in [5, 6] {
    let f = Fixture::new();
    let locked = f.create().await;
    let mut header = locked.transcript().unwrap().header.clone();
    drop(locked);
    header.version = version;
    let mut old = record_line(&TranscriptRecord::Header(header)).unwrap();
    let mut first = serde_json::to_value(TranscriptRecord::User(user("r1", "keep this"))).unwrap();
    let settings = &mut first["settings"];
    let id = new_uid();
    let mut profile_config = settings["configuration"].clone();
    if version == 5 {
      for (config, mode) in [(&mut settings["configuration"], "automatic"), (&mut profile_config, "always_ask")] {
        config.as_object_mut().unwrap().remove("privacyMode");
        config["toolApproval"] = Value::from(mode);
      }
    } else {
      profile_config["privacyMode"] = Value::from("unrestricted");
    }
    settings["appliedProfile"] = serde_json::json!({"id":id,"name":"Old","configuration":profile_config});
    old.push_str(&format!("{first}\n"));
    old.push_str(&record_line(&TranscriptRecord::End(end("r1", TurnOutcome::Completed))).unwrap());
    fs::write(f.path(), &old).await.unwrap();

    let mut locked = f.lock().await;
    let settings = &locked.transcript().unwrap().turns[0].user.settings;
    assert_eq!(settings.configuration.privacy_mode, crate::query_configuration::PrivacyMode::Guarded);
    let mut next = user("r2", "next");
    next.settings.applied_profile = settings.applied_profile.clone();
    next.settings.configuration.privacy_mode = crate::query_configuration::PrivacyMode::Private;
    locked.append_user(next).await.unwrap();
    let bytes = locked.bytes().await.unwrap();
    let appended: Value = serde_json::from_slice(bytes.strip_prefix(old.as_bytes()).unwrap()).unwrap();
    assert_eq!(appended["settings"]["appliedProfile"], serde_json::json!({"id":id,"name":"Old"}));
    assert_eq!(appended["settings"]["configuration"]["privacyMode"], "private");
    let saved = f.read().await.unwrap();
    assert_eq!(saved.turns.len(), 2);
    assert_eq!(
      saved.turns[1].user.settings.configuration.privacy_mode,
      crate::query_configuration::PrivacyMode::Private
    );
  }
}

#[test]
fn an_earlier_format_is_refused() {
  let header = format!(r#"{{"type":"header","version":4,"queryItemId":"{}","createdAt":1}}"#, new_uid());
  let error = parse_transcript(format!("{header}\n").as_bytes()).err().unwrap();
  assert!(error.message().contains("transcript format 4"), "{}", error.message());
}

#[tokio::test]
async fn incomplete_last_line_is_ignored_then_truncated() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  drop(locked);
  let complete = file_len(&f.path()).await;
  append_raw(&f.path(), b"{\"type\":\"end\",\"requestId\":\"r1\",\"outc");

  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.revision(), 1);
  assert!(transcript.turns[0].end.is_none());

  let mut locked = f.lock().await;
  assert_eq!(file_len(&f.path()).await, complete);
  finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "answer")]).await;
  drop(locked);
  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.turn_status(0, false), TurnStatus::Completed);
}

#[tokio::test]
async fn malformed_record_before_last_line_is_an_error() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  drop(locked);
  append_raw(&f.path(), b"not json\n");
  assert!(read_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.is_err());
  assert!(try_lock_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.is_err());
}

#[tokio::test]
async fn turn_without_end_is_running_or_interrupted() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  locked.append_user(user("r1", "first")).await.unwrap();
  assert!(chat_is_locked(&f.user_id, &f.query_item_id));
  assert_eq!(locked.transcript().unwrap().turn_status(0, true), TurnStatus::Running);
  drop(locked);
  assert!(!chat_is_locked(&f.user_id, &f.query_item_id));

  let mut locked = f.lock().await;
  assert_eq!(locked.transcript().unwrap().turn_status(0, false), TurnStatus::Interrupted);
  locked.append_user(user("r2", "second")).await.unwrap();
  finish_turn(&mut locked, "r2", TurnOutcome::Completed, vec![message("assistant", "answer two")]).await;
  drop(locked);

  let transcript = f.read().await.unwrap();
  assert_eq!(transcript.turn_status(0, true), TurnStatus::Interrupted);
  assert_eq!(transcript.revision(), 2);
  assert_eq!(
    history_json(&transcript),
    serde_json::json!([{ "role": "user", "content": "second" }, { "role": "assistant", "content": "answer two" }])
  );
}

#[tokio::test]
async fn second_lock_is_rejected() {
  let f = Fixture::new();
  let locked = f.lock().await;
  assert!(try_lock_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap().is_none());
  let other = new_uid();
  assert!(try_lock_transcript(f.data_dir(), &f.user_id, &other).await.unwrap().is_some());
  drop(locked);
  assert!(try_lock_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap().is_some());
}

#[tokio::test]
async fn turn_must_end_the_last_turn() {
  let f = Fixture::new();
  let mut locked = f.create().await;
  assert!(locked.append_end(end("r1", TurnOutcome::Completed)).await.is_err());
  locked.append_user(user("r1", "first")).await.unwrap();
  let len = file_len(&f.path()).await;
  assert!(locked.append_end(end("other", TurnOutcome::Completed)).await.is_err());
  assert!(locked.append_request(request("other", 1, 2)).await.is_err());
  assert_eq!(file_len(&f.path()).await, len);
  locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
  assert!(locked.append_end(end("r1", TurnOutcome::Completed)).await.is_err());
  assert!(locked.append_request(request("r1", 1, 2)).await.is_err(), "nothing is added to an ended turn");
  drop(locked);
  assert_eq!(f.read().await.unwrap().revision(), 1);
}

#[tokio::test]
async fn create_and_remove() {
  let f = Fixture::new();
  let mut locked = f.lock().await;
  assert!(locked.append_user(user("r1", "first")).await.is_err());
  drop(locked);
  let mut locked = f.create().await;
  assert!(locked.create(1, None).await.is_err());
  // A running turn holds the lock, so its transcript is kept.
  assert!(!remove_transcript_unless_locked(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap());
  assert!(f.read().await.is_some());
  drop(locked);
  assert!(remove_transcript_unless_locked(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap());
  assert!(f.read().await.is_none());
  assert!(remove_transcript_unless_locked(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap());
}

#[tokio::test]
async fn orphan_transcripts_are_removed() {
  let f = Fixture::new();
  drop(f.create().await);
  let orphan_id = new_uid();
  let mut locked = try_lock_transcript(f.data_dir(), &f.user_id, &orphan_id).await.unwrap().unwrap();
  locked.create(1, None).await.unwrap();
  drop(locked);
  let chats_dir = f.path().parent().unwrap().to_path_buf();
  fs::write(chats_dir.join(".artifact-x.tmp"), b"partial").await.unwrap();
  fs::write(chats_dir.join("notes.txt"), b"unrelated").await.unwrap();
  let orphan_marker = chats_dir.join(format!("{}.storage.json", new_uid()));
  let live_marker = f.path().with_extension("storage.json");
  fs::write(&orphan_marker, b"orphan").await.unwrap();
  fs::write(&live_marker, b"live").await.unwrap();

  let live = f.query_item_id.clone();
  let (removed, markers) = remove_orphan_transcripts(f.data_dir(), &f.user_id, |id| *id == live).await.unwrap();
  assert_eq!(removed, 1);
  assert_eq!(markers, [live]);
  assert!(f.read().await.is_some());
  assert!(read_transcript(f.data_dir(), &f.user_id, &orphan_id).await.unwrap().is_none());
  assert!(!chats_dir.join(".artifact-x.tmp").exists());
  assert!(chats_dir.join("notes.txt").exists());
  assert!(!orphan_marker.exists());
  assert!(live_marker.exists());
  assert_eq!(remove_orphan_transcripts(f.data_dir(), &new_uid(), |_| false).await.unwrap(), (0, vec![]));
}

#[test]
fn path_requires_uids() {
  let user_id = new_uid();
  assert!(transcript_path("/data", &user_id, &"../escape".to_owned()).is_err());
  assert!(transcript_path("/data", &"x".to_owned(), &new_uid()).is_err());
  let path = transcript_path("/data", &user_id, &user_id).unwrap();
  assert_eq!(path, PathBuf::from(format!("/data/user_{}/chats/{}.chat", user_id, user_id)));
}

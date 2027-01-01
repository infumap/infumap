# Stop background work

If a chat starts 117 work items by mistake, stop the remaining work in one click from the
chat or the global **Background work** popover. Both show the same row while the batch is active.

```text
Companies · Summary
1 running · 93 queued                      [Stop batch]
```

**Stop batch** keeps the work items and their saved answers. The chat composer's **Stop**
still ends only the response. If the model makes another call that queues work, that call
starts a separate batch.

Skip pause/resume, table controls, confirmation prompts, deletion and batch history.
The queue will be empty at deployment. No migration or special handling for earlier queued runs.

## Implementation order

### 1. Tag pending runs (done)

- Generate one batch ID per enqueue operation in
  [WorkRunner](../../infumap/src/web/routes/command/work_items/runner.rs), covering direct runs,
  fill-and-run and chat. Give reruns a fresh ID. Leave already pending items in their original batch.
- Store the ID in the existing server-only
  [`work_execution`](../../infusdk/rust/src/item/work.rs) data. For chat, also pass through the query
  item ID and request ID from [chat execution](../../infumap/src/web/routes/command/chat/execution.rs).
  These identify the originating turn even if it starts several batches.
- The existing item write, restart recovery and cleanup already handle the lifetime of this data.
  Keep permissions unchanged and origin IDs out of shared items and transcripts.

### 2. Derive the active batches from the queue (done)

- Take the distinct IDs in the runner's `waiting` and `running` collections. Read each item's
  current status, keeping only the signed-in owner's queued and running items. The runner can
  retain a finished item briefly while publishing its log.
- Group by batch ID. Return the ID, optional chat origin, queued and running counts and a short
  label from a representative item's location and field. Fall back to **Work items**.
  When the last item finishes, the row disappears naturally. No batch registry or completion counters.
- Include the summary in [container sync](../../infumap/src/web/routes/command/mod.rs).
  Use the [web client's existing two-second loop](../../web/src/server.ts) even if the source
  table is closed. Share one current snapshot across both views and clear it on account change.

### 3. Stop a batch using existing cancellation (done)

- Extend [`cancel-work-items`](../../infumap/src/web/routes/command/work_items/mod.rs) with
  `{batchId}`. Use the same queue lookup to find candidates. Recheck owner, batch ID and
  pending status as part of each cancellation write so a stale click cannot stop a newer run.
- Allow another item to start or finish while Stop works through the batch. Return the actual
  stopped count and refresh the snapshot. Keep existing cancellation and retry behaviour,
  including that **Retry failed** can pick up cancelled work.

### 4. Render one shared row in two places (done)

- Show the label, running and queued counts and **Stop batch**. Disable Stop while the request
  is pending. Report how many stopped or show the error. Leave remaining work accessible.
- Place **Background work** beside Chat in the [toolbar](../../web/src/components/toolbar/Toolbar.tsx).
  Adjust [toolbar sizing](../../web/src/components/toolbar/toolbarDividers.ts). Badge the number
  of pending items across all batches. Hide the badge at zero.
- In [ChatPanelTranscript](../../web/src/components/items/ChatPanelTranscript.tsx), show matching
  rows under the prompt outside collapsible activity. Match both query and request IDs.
  Use the [existing sync after tool completion](../../web/src/items/chat.ts) so Stop is available
  while the model responds. Keep it available after the response ends or the chat reopens.

### 5. Verify the 117-item case (done)

Both the runner tests and the Chromium check used temporary data and scripted replies on
`127.0.0.1`. The browser check ran against a local Infumap server with two test accounts.

- In [runner tests](../../infumap/src/web/routes/command/work_items/run_tests.rs), finish 23 items,
  hold further model replies and check for 1 running and 93 queued. Stop the batch. Verify 94
  stopped, the 23 answers remain and a late reply cannot overwrite a cancelled run.
- Check that another batch in the same field, a different owner and a later rerun are unaffected.
  Repeat Stop and verify that a pending batch retains its identity across a server restart.
- In the browser, stop from the live chat, then repeat from the toolbar after closing the panel,
  navigating away and reloading. Check the badge and that shared chat readers see no controls.

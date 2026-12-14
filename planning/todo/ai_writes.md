# AI writes to Infumap

These follow-ups come from the [add experiment](../done/ai_writes.md#the-add-experiment) and
[update tool](../done/ai_writes.md#changing-existing-items). Later work may have resolved some of the
original questions and deferred items, especially those involving [write grants](../done/chat_page_context.md).

## Checks from the implementation notes

- Compare estimated note heights with rendered heights on a few real pages (add step 1).
- Check what happens in the browser when Infumap is disabled while writes are enabled (add step 6).
- Check the picker, labels and a live chat with an attached page in the browser. The press-release rename
  was left to the user (update step 7).
- Check moves, trash, table column changes and conversions end to end in the browser (update steps 8–10).

### Approval preview (update step 11)

- Not checked end to end in a browser yet.

## Evaluation

- **Tasks.** 15–25, from real use, run against a fixed snapshot. Categories to cover, each with real content:
  1. Lay out a summary of some documents on an existing spatial page, beside what it relates to.
  2. Build a comparison table with ratings, website notes and a page per row.
  3. Append rows to an existing table from information in documents.
  4. Fill an empty column (ratings, a status) of an existing table.
  5. Put dated items from a document on a calendar page.
  6. Create a list page of document pages from a long note or file.
  7. Attach a short summary to each of several files and pages.
  8. Gather links to relevant items onto a page.
  9. Add into a document page after a given block.
  10. Add to a sorted list page with and without a position, and to a page outside the scope (both failures
      should be clean and the retry right).
- **Harness.** A script that restores the snapshot on a throwaway server, runs each task through the real chat
  endpoint for each model, and keeps the transcript, the tool calls and a Playwright screenshot of each destination.
- **Measured.** Calls per task, validation errors and whether the model recovered, overlap warnings, wrong
  destinations, wrong types (block Markdown, tables as notes, pages where a composite fits), off-by-one columns,
  forgotten `sort: manual`, reads without `blockLinks` before anchoring in a document page, incomplete work.
  Correctness and layout quality are judged by looking, with a short rubric.
- **Variables.** Model; the explanation (with and without examples); loose and typed schemas.

### Add experiment steps 7–8

7. **Harness and task set.**
   - The throwaway server, restored from a copy of real data before each run.
   - A script that runs each task through the chat endpoint for each model (local llama-server, OpenRouter) and
     keeps transcripts, tool calls, errors and Playwright screenshots, with a summary table.
   - The tasks come from your real use.
8. **First round, then iterate.** The local models first, then frontier models. Change the explanation and the API
   in response to what the round shows, not in anticipation.

## Open questions

1. **Created pages sort by title**, as in the UI, so the model has to ask for `manual`. Right, or is that a
   default the UI should change anyway?
2. **Anchors matching a link's target:** acceptable for the experiment, or should reads give placement ids?
3. **The chat panel:** offer `infumap_write` there by default during the experiment, or opt in per chat?
4. **The authorization rule:** is "owned, and in scope or attached" acceptable on the throwaway server?

## Deferred

From the earlier design, needed before writes ship for real, not for the experiment:

- Durable atomic batches and recovery; retry identity per tool call.
- Undo per turn, with rules for items the user has since changed.
- Write authority separate from read scope: captured destination, chosen write targets, approval to expand.
- A default insertion cursor and an omitted destination.
- Revision and stale-anchor checks; column schema checks.
- Moves; filling an occupied or first cell; rewriting and deleting; groups, pinning and page settings.
- A `cell` destination as a convenience, if off-by-one column errors turn out common.
- An approval preview that shows the items rather than the call.
- A fixed timezone contract for calendar reads and writes, which would also allow a time of day.

## Later ideas from the update proposal

A sub-agent fan-out (one sub-agent per item, for tasks like renaming 200 press releases) is a separate later piece.
It uses this tool; nothing here depends on it.

See also the [discussion of grouping and ungrouping](../done/ai_writes.md#moves).

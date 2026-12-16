# Faster, more reliable high-quality PDF extraction

Historical plan for the first reconstruction improvements. See the
[current plan](../todo/pdf_reconstruction.md) for the follow-up. Prompt
version 4 superseded the financial checks described in step 4 below.

## What went wrong

The first run of the 52-page FCT presentation stopped on the contents slide.
The final attempt reached [check_coverage](../../tools/gpu/pdf_extract/page_quality.py)
and rejected the shape of `aliases`, the model's mapping of headings and notes to
equivalent Markdown excerpts. The error tells us nothing about which content, if
any, was missing. Retrying the whole page can repeat the same mistake.

On the M1 Max with 64 GB and Qwen4 35B Q6, one cover slide call spent 65.5 seconds
processing 12,812 input tokens and 1.1 seconds generating 48 tokens. We currently
send three images per reading, with up to three readings per attempt and two
attempts. Reduce repeated image processing first. Keep the same shared model for
chat and extraction, including the 9B profile.

## What counts as a usable result

| Outcome | Action |
| --- | --- |
| Complete page, including a confirmed blank or decorative page | Save it in its physical position. |
| Usable text with a specific uncertainty, such as a disputed printed unit | Preserve what is visible, mark the uncertainty inline and show a page warning. |
| Optional verification data is malformed | Check the Markdown directly. Discard unusable evidence. Escalate only if a substantive question remains. |
| Missing panel, unresolved conflicting assignments, truncated output or unreadable substantive page | Try a focused repair. If unresolved, save the reason, continue with later pages and withhold publication. |
| Source or model changed, service unavailable, cancellation or exhausted document budget | Stop the run. Avoid repeating a document-wide failure on every remaining page. |

Keep the last successful extraction active until a complete replacement is ready.
Never fill a gap with standard text, a guessed value or an empty page marker.

## Implementation order

### 1. Fix the contents slide failure in isolation

- In [page_quality.py](../../tools/gpu/pdf_extract/page_quality.py), check the normalized
  heading and note phrases against the final Markdown first. Require no aliases for
  phrases already present. For unmatched phrases, accept only well-formed pairs that
  refer to the requested phrase and a real excerpt. Ignore malformed or extraneous
  entries without dropping the remaining coverage and figure checks.
- Report the actual unresolved heading, note or figure and page number. Distinguish
  malformed supporting data from a missing passage. Avoid logging page bodies.
- Keep this change independent of new prompts and job formats so the existing failed
  run can use **Retry** with its saved first page while the configuration matches.
  We don't have the rejected response, so this fix alone may not resolve page 2.

### 2. Measure where time goes

- Extend [page_vision.py](../../tools/gpu/pdf_extract/page_vision.py) and
  [page_worker.py](../../tools/gpu/pdf_extract/page_worker.py) diagnostics. Record
  rendering time, view sizes, input and output tokens, elapsed time and reason for
  each call, including failed attempts. Use server prompt and generation timings
  when available. Keep queue wait separate from processing.
- Emit one concise summary per page with outcome, warnings and total elapsed time.
  Compare wall time per usable page and total document time across machines.
  A faster token rate alone is insufficient.

### 3. Make one Markdown reading the normal path

- Start with a single full-page view and positioned native text where available.
  Use a smaller overview for clearly simple layouts. Keep sufficient resolution for
  scans, small print and dense layouts. Sparse native text alone cannot distinguish
  a cover from a chart embedded as an image. Keep the existing blank-page shortcut.
- Ask for Markdown with a small set of fields for status, warnings and regions
  needing closer inspection. Remove mandatory figure coordinates, aliases and
  arithmetic inventories from the ordinary reading. Keep page markers under
  application control. Treat all document content as untrusted data.
- Preserve headings, units, signs, periods, table relationships, footnotes and
  reporting basis. Label qualitative **Visual observations** separately. Keep
  unknown values explicit.
- Change [the Python validator](../../tools/gpu/pdf_extract/page_reconstruction.py) and
  [the Rust validator](../../infumap/src/ai/text_extraction/reconstruction.rs)
  together. Both currently require an independent reading for every nonblank page.
  Record which checks actually ran. Retain page identity, completeness, model,
  source, prompt version and separator checks. Coordinate the rollout below.

### 4. Spend a second call where it can change the answer

- Use page layout, small text, numerical density, native-text discrepancies,
  suspiciously short output and model uncertainty to decide where to look again.
  Cover pages, contents and section dividers should normally finish after one call.
- For dense financial charts, independently read the relevant region with its
  headings, axes, legend and notes. Compare values by metric, period, series and
  unit. Matching numbers alone cannot detect a swap between columns. Check sums
  only where scope, units and rounding allow it.
- For a particular omission, request the missing material with enough surrounding
  context to place it. Reuse good work. Generate crops on demand. Allow a corrected
  full reading for truncation or a wholly unusable first response. Budget at most
  two inference calls per page per pass, within the existing deadline. Remove the
  outer retry that repeats the entire pipeline.
- Keep the single-page and whole-document service endpoints on the same reading
  policy. Preserve the synchronous document endpoint's complete-result guarantee.

### 5. Continue past isolated failures and retry only missing pages

- [The gateway](../../tools/gpu/gateway/reconstruction.py) currently stops at the
  first error. Its page list, `resume_after` and [Infumap's runner](../../infumap/src/ai/text_extraction/reconstruction.rs)
  all assume a contiguous prefix. Track results and failures by physical page
  number. Separate current page, attempted count and usable count.
- Distinguish page failures from service and source failures at
  [the PDF service boundary](../../tools/gpu/pdf_extract/page_sources.py).
  Keep one upload per job, per-page GPU locking, bounded memory and deadlines.
  Return a list of available page numbers and per-page errors even when there are gaps.
- Save each validated page atomically. On restart or **Retry**, revalidate saved
  files and request only the missing or invalid pages when the source, model,
  page count and prompt identity match. Reuse valid pages after a gap. Preserve
  cancellation, cleanup, retention and protection against late responses.
- End an incomplete pass with an actionable summary such as “51 of 52 pages saved.
  Page 2 needs attention.” Keep publication blocked until every physical page
  validates in order. Keep the existing atomic publication and search update.

### 6. Let owners inspect progress in ⓘ

- Extend [the existing popup](../../web/src/components/toolbar/PdfExtractionInfo.tsx)
  with the current page, saved count, warnings, unresolved pages and **Retry missing
  pages**. Provide a page selector for inspecting completed Markdown during a run or
  after failure. Label previews as unpublished and keep the active version visible.
- Serve validated checkpoints from Infumap through [generated file reads](../../infumap/src/web/routes/files.rs).
  Verify ownership, source, request and page identity. Use the existing remote
  session handling. Never expose the GPU gateway directly to the browser. Keep
  previews out of chat, work items, fragments and search.
- Update the user help and GPU service guides for the new behaviour.

## Rollout decisions

Before changing versioned behaviour, confirm how to handle existing failed,
running and staged jobs when the prompt changes, and how to support mixed
gateway and Infumap versions during the move beyond `resume_after`. The existing
prompt version is 2. Give the new reading policy a distinct version. Never
combine pages from incompatible runs or silently regenerate published PDFs.

## Quality and performance targets

The FCT slides were one example, not a representative reference. Keep prompts
and checks free of rules for particular documents, subjects or languages.
Judge changes across varied documents: slides, scans, multi-column papers,
long tables and non-English text. Compare elapsed time, calls, warnings and
unresolved pages for simple and dense pages separately. The goal is a complete
result with fewer repeated readings and no silent loss of material content.

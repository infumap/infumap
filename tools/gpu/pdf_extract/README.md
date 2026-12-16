# PDF Extract

This is a small HTTP service for extracting uploaded PDFs to Markdown for
search. It uses the PDF's text layer through
[Docling](https://github.com/docling-project/docling), and falls back to Docling
with full-page OCR ([RapidOCR](https://github.com/RapidAI/RapidOCR)) for the
whole document when the PDF is mostly scanned or its text layer is unusable.

Intended for burst or long running use.

## What It Does

- accepts a multipart `file` upload at `POST /pdf-extract`; other fields are ignored
- offers `POST /pdf-extract-native` for strict native text extraction without OCR
- returns Markdown and extraction metadata as JSON, including the backend
  (`docling` or `docling_ocr`) and the reason for any OCR fallback
- runs ordinary extraction in a fresh Docling worker process
- offers [page](#reconstruct-one-page) and [whole-document](#reconstruct-a-document)
  reconstruction with the shared vision model
- uses a fixed extraction policy chosen by the tool

## Start The Service

Requirements:

- `python3` 3.10 through 3.13
- `python3-venv`

Set `PYTHON_BIN=/path/to/python3.13` if your default `python3` is too old or too new.
On macOS, `brew install python@3.13` is enough for the launcher to find it.

From the repo root:

```bash
./tools/gpu/pdf_extract/run.sh
```

On first run this creates `tools/gpu/pdf_extract/.venv` for the service process
and installs:

- `fastapi`
- `uvicorn`
- `python-multipart`
- `pypdfium2`
- `Pillow`, `httpx` and `markdown-it-py` for page reconstruction

It also creates `tools/gpu/pdf_extract/.venv-docling` using
`requirements-docling.txt`: Docling with PyTorch and RapidOCR. Ordinary extraction
runs in Docling worker processes started from this environment, so the service
process itself stays a small web stack. The launcher installs each
environment's requirements again when its requirements file changes. Both
virtualenvs are retained on exit.

By default the service listens on `127.0.0.1:8790`.

`run.sh` supervises a `uvicorn` process. If the text extraction service crashes
(including a segfault), the script logs the exit and restarts it automatically after
a short delay. Pressing `Ctrl-C` still stops the supervisor cleanly.

Optional environment variables:

- `TEXT_EXTRACTION_HOST`
- `TEXT_EXTRACTION_PORT`
- `TEXT_EXTRACTION_VENV_DIR`
- `TEXT_EXTRACTION_DOCLING_VENV_DIR` (default `.venv-docling` next to `app.py`)
- `TEXT_EXTRACTION_RESTART_DELAY_SECS`
- `TEXT_EXTRACTION_MAX_UPLOAD_BYTES`
- `TEXT_EXTRACTION_CONVERSION_TIMEOUT_SECS`
- `TEXT_EXTRACTION_WORKER_SLOT_WAIT_TIMEOUT_SECS`
- `TEXT_EXTRACTION_OCR_LANG` (default `english`; set `latin` for accented
  European text). Other values stop the service at startup.
- `PYTHON_BIN`

Examples:

```bash
TEXT_EXTRACTION_PORT=9000 ./tools/gpu/pdf_extract/run.sh
```

```bash
TEXT_EXTRACTION_OCR_LANG=latin ./tools/gpu/pdf_extract/run.sh
```

## Access Over SSH

If the service is running on `my-host`:

```bash
ssh -L 8790:127.0.0.1:8790 my-host
```

(locally)

Then use `http://127.0.0.1:8790` locally as if the service were running on your laptop.

## Access Over VPN

If you bind the service to `0.0.0.0` and want to reach it directly over a WireGuard VPN, the machine running the service must allow the inbound TCP port and the VPN hub must allow forwarded peer-to-peer traffic.

Example service startup on the admin Mac (`10.0.0.10`):

```bash
TEXT_EXTRACTION_HOST=0.0.0.0 ./tools/gpu/pdf_extract/run.sh
```

If your VPN hub is the VPS from the Raspberry Pi deployment guide and it uses `sudo ufw default deny routed`, add an explicit routed allow rule there for the Infumap host (`10.0.0.2`) to reach the text extraction service on the admin Mac (`10.0.0.10`):

```bash
sudo ufw route allow in on wg0 out on wg0 from 10.0.0.2/32 to 10.0.0.10/32 port 8790 proto tcp
sudo ufw reload
```

Then point Infumap at:

```text
http://10.0.0.10:8790/pdf-extract
```

If `10.0.0.1` can reach the service but `10.0.0.2` cannot, that usually means the VPN hub is still dropping forwarded `wg0` peer-to-peer traffic.

## Extract A File

Example upload request:

```bash
curl -sS \
  -F "file=@/path/to/document.pdf" \
  http://127.0.0.1:8790/pdf-extract
```

Print only the markdown:

```bash
curl -sS \
  -F "file=@/path/to/document.pdf" \
  http://127.0.0.1:8790/pdf-extract \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["markdown"])'
```

## Endpoints

- `GET /`
- `GET /healthz`
- `GET /gpu-tools`
- `POST /pdf-extract`
- `POST /pdf-extract-native` (discovery capability `pdf_extract_native`)
- `POST /pdf-reconstruct-page?page=1` (direct PDF service only)
- `POST /pdf-reconstruct` (direct PDF service only)
- `POST /convert` legacy alias

## Reconstruct one page

Start [GPU tools with a vision model](../README.md#choose-the-shared-vision-and-chat-model)
and wait for the model to load. Send the PDF directly to the PDF service on
the GPU host. Choose the physical page counting from 1, including the cover
and blank pages.

```bash
curl -sS --fail-with-body -F 'file=@/path/to/slides.pdf' \
  'http://127.0.0.1:8790/pdf-reconstruct-page?page=15'
```

The response contains one Markdown section. Page 15 starts with
`{14}--------`. A uniform blank page gets only its marker and skips inference.
Prompt version 5 starts with one model call per nonblank page. The model
sees the full page and any positioned native text. The first reading asks
the model to show which items share a label, where paths split or merge
and which series each value belongs to. A table or labelled sequence can
stand alone. Extra visual detail goes under **Visual observations** beside
the figure. The model is asked to preserve the author's calculations and
forecasts and leave further analysis to the chat. Only a confirmed blank
or purely decorative page can have an empty body.

High-quality extraction requests high reasoning effort for transcription,
review and rereads. The PDF worker sends `reasoning_effort=high` and
`chat_template_kwargs.enable_thinking=true` on each request. The launcher's
`llama reasoning: off` line describes the shared default. Chat and image
tagging keep their own settings. Actual reasoning depends on the server and
model template. The worker uses temperature 1.0, `top_p=0.95`, `top_k=20`
and `min_p=0.0`. Readings can vary between runs. Thinking shares the output
budget with the final answer (12,288 tokens on the first call and 16,384
on the second).

PDFium renders the page. For each nonblank page the worker compares its
positioned text with word cells from `docling-parse` in the existing Docling
environment. This runs automatically. It uses the original PDF, skips
Docling's model pipeline and does not read the standard Markdown. Both
parsers read the same embedded text, so both can be wrong. Pages with no
embedded text rely on the vision model alone.

The worker matches words by position and sends one set of hints. It can
recover missing words over areas with visible detail. If the parsers disagree
on a number, the initial reading gets neither candidate at that location.
The reviewer can check the alternatives against the image. A `native_conflict`
warning points to a region that still needs checking. Existing v5 checkpoints
are reused on retry. Run high-quality extraction again to reread a published PDF.

Each page gets at most two model calls within one deadline.

- A complete reading can finish in one call. Small print, dense layout,
  image texture, a straightforward figure, suggested inspection areas or
  truncated hints alone do not require another reading. Signs of embedded
  print (`possible_print`) remain in the coverage log. They trigger a reread
  only when the model marked the page decorative and returned no text.
- Complex figures, including diagrams without numbers, get a second look.
  The reviewer sees the image and draft together. It checks paths, groups,
  legends and assignments against the image. A local review can use a
  full-page overview and an enlarged detail.
- The reader includes photographs that convey information. The worker
  measures layout once per page, including all photographs, and uses the
  same measurements for both readings.
- Scans, suspected omissions, uncertain passages, table structure problems
  and conflicting values also trigger review.
  The model can confirm the draft, edit individual passages or supply the
  entire corrected page.
- An unusable or grossly short first response or a possible false blank can
  receive a fresh full-page reading without the draft. A less severe length
  discrepancy alone produces a warning.

For tables, the reader combines grouped headings, dates, units and footnote
markers into one header row so that each column keeps its meaning when a
long table is split into search fragments. A gap in the column headings or
a suspected second header row can trigger a `table_header` review. Check the
page warning against the PDF if the structure remains ambiguous. When two
cells appear in the same Markdown table but their pairing differs from the
PDF layout, a `table_row` review checks the image. Alignment alone outside
the table is diagnostic (`row_context`).

After reviewing the printed text, the worker restores HTTP and HTTPS links
from PDF annotations without visiting them. It attaches a destination to a
unique matching label or lists it under **PDF links** on the same page.
The worker examines up to 1,024 annotations and keeps up to 64 distinct
web destinations per page. The page log and `metadata.web_links` report
the count. The page log omits the addresses.

The worker groups related hints before selecting up to 16 review issues.
The draft inspection in an opt-in debug report shows the same issue IDs
as the reviewer's `checked` answers. A reviewer can confirm the draft by
quoting it and describing the visible evidence for a numbered issue. If
the reply says `complete` and supplies only checks, at least one check must
validate before the worker treats it as `unchanged`. Other issues still
undergo the usual checks. Each explicit omission needs a new quote from
the corrected page. The model checks printed values, ranges
and qualifiers against the image. The worker counts source occurrences
separately from visual commentary. It cannot verify a model's interpretation
of a chart from the wording of its description.

For coverage and loss checks the worker reads the visible text of the
Markdown. List markers, formatting and link destinations do not count as
printed content. For example, `- 25 participants` contributes 25, while
`-25` keeps its minus sign. Code stays literal and table cells stay
separate. Exact quotes, edits and publication use the original Markdown.

The worker matches local edits against the original draft. If an optional
addition cannot be placed, independent corrections can survive. A failed
required edit or unresolved substantive relationship blocks the page.
If an optional review is malformed, truncated or loses supported content,
the worker discards the proposal and checks the original draft again.
Keeping the draft adds a warning and preserves outstanding issues, including
disagreements with the embedded text. Explicitly missing content or a
required reread still needs a complete response. A timeout or service error
cannot be cleared by retaining a draft.

The worker rejects a correction that removes a value or whole passage
present in the draft and creates a new gap against the embedded text.
For prose the reviewer can explain a removal by quoting the omitted text
and describing the visible evidence. Both parsers can agree on duplicated
or hidden text. Agreement alone cannot establish a visible omission.
Unexplained drops in word or number counts alone warrant a warning. A
grossly shortened rewrite can still be rejected even on a scan. Check
flagged passages and table assignments against the rendered PDF.

The whole-page reviewer retains the v5 checkpoint format. **Retry missing
pages** can reuse valid v5 pages from the earlier reviewer, including their
original warnings. Newly read pages have `metadata.review_policy` set to
`whole_page`. After a correction, `metadata.verification.changed` indicates
whether the Markdown changed.

Inspect `metadata.warnings` for details that still need checking. When
available, a warning includes nearby text or an approximate position measured
from the upper left of the page. An unchanged review keeps unresolved warnings.
Resolving an inline `[unclear]` marker requires evidence for its replacement.

On an incomplete page, `metadata.verification.regions` identifies missing
or disputed content that needs restoring. On a complete page, any suggested
regions are diagnostic only (`review_area`). The inspection log still counts
text-order differences when all words are present. The worker checks numbers
separately. Review explanations are in the model replies in private debug
reports when those reports are enabled and saved.

`uniform_blank` records
the pixel check and `markdown_checked` records structural validation of a
model reading. `final_checked` records that the worker accepted the page.
`action` and `reasons` explain any follow-up. New reviews set
`independent_reading` to false. Seeing the draft can lead the model
to repeat a mistake. Check important figures against the original PDF.

The worker sends the rendered page and any positioned native text to the
same `llama-server` used for chat. If you run the PDF service by itself,
`IMAGE_TAGGING_LLAMA_SERVER_URL` selects that server (default
`http://127.0.0.1:18080`). With an external server, the selected page's
images and text leave the PDF host.

For nonblank pages, inspect `metadata.model`, `metadata.views` and
`metadata.resolution_check`. The worker renders up to 2,880 pixels on
the long edge and 5.4 megapixels. It reduces the view to 1,600 pixels
only for sparse, large text with little detail outside the word boxes.
Scans without native text keep the full rendering budget. For a focused
review the worker renders a smaller overview and a new crop directly from
the PDF. Each call records its own view sizes. The resolution check
compares reported or estimated image tokens with an
approximate budget for the bundled Qwen models. `possible_downsampling`
means the model may have reduced the detail. Check the server's image
token limit. `unavailable` means the server supplied too little information
to check. Token counts cannot establish whether the model read a label
correctly.

## Background jobs in Infumap

Start the [combined services](../README.md#choose-the-shared-vision-and-chat-model)
and use [**ⓘ → Run high-quality extraction**](../../../docs/chats.md#high-quality-pdf-extraction).
The PDF service uses the same vision model as chat. The gateway takes the
extraction lock for one page at a time. Chat can wait for a model call even
while the gateway is accepting chat requests.

- **Progress.** Reopen **ⓘ** to see the current physical page, saved count,
  warnings and **Unresolved pages**. The owner can choose a saved page under
  **Unpublished preview** during a run or after failure. Infumap reads the
  saved Markdown from disk without making another model call.
  Closing the popup leaves the job running. For direct clients, poll
  [the gateway job](../README.md#background-pdf-reconstruction) and compare
  `completed_pages` with `page_count`. A job can return to `queued` between
  pages while it waits for the lock. The count includes resumed pages.
  Read `current_page` for the physical page in progress. A rendering or
  reading failure on one page can leave a gap while later pages finish.
  The gateway records these failures in `page_errors`. A model change,
  unavailable service or document deadline stops the pass.
- **Cancellation.** Use **Cancel** in Infumap for jobs it owns. Infumap
  discards unfinished work, including completed pages from that attempt.
  The previous published text stays active. A retry after cancellation
  starts at page one. Direct clients can delete their own gateway job to
  stop processing and release the source and buffered results.
- **Recovery.** Gateway jobs and uploads live in memory. Infumap saves
  completed pages on disk and resumes pending requests on startup. If
  the gateway loses a job, Infumap can upload the PDF again and continue
  from its saved pages. A changed document, page count, model identity or
  prompt version invalidates the resume token. After a failure, fix the
  reported problem and choose **Retry missing pages** if pages are missing,
  or **Retry** for other failures. Infumap rechecks all saved pages
  and requests only missing or invalid ones when the token still matches.
  Publication waits until every page validates. Infumap retains failed checkpoints
  for seven days. A completed publication survives service restarts and
  model changes. After upgrading to prompt version 5, choose **Retry** to restart
  an unfinished request from an earlier prompt version from page 1. This also applies to complete
  results that had yet to be published.

### Reading reconstruction timings

Look for one `PDF page` line per processed page in the GPU tools log.
`elapsed_ms` includes the waits for the gateway GPU lock and the PDF worker
slot. `processing_ms` excludes both waits. `render_ms` covers opening the
PDF, preparing native text and encoding the views. View sizes are in pixels.
`numeric_joins` counts boundaries removed between numeric parts close
together on the page, such as a decimal point separated from its digits.

Look for `docling_parse=ok` to confirm the second parser contributed.
The bracketed counts are also in `metadata.native_comparison`. Its
`elapsed_ms` includes helper startup and matching, within `render_ms`.
`agreed` counts matching groups, `different` records differences in wording,
`added` counts extra words, `replaced` counts repaired groups and
`conflicts` counts regions with competing numeric readings. `invisible`
counts matched groups with invisible text such as an existing OCR layer.

`empty` means the parser returned no usable words. On `geometry`,
`misaligned` or `comparison_limit`, the worker could not safely compare
the word boxes. In these cases and on parser failures it keeps PDFium's
evidence. The helper gets up to ten seconds or a tenth of the remaining
page time, whichever is shorter. If `unavailable` or `failed` repeats,
check the Docling Python path printed at startup and the installation in
`TEXT_EXTRACTION_DOCLING_VENV_DIR`.

Each entry in `calls` gives the attempt number, purpose, outcome, wall time,
input/output tokens and server prompt/generation milliseconds, in that order.
The second call is labelled `repair` or `reread`. An optional `probe` measures
the separate request to estimate image tokens. A question mark means the
server did not report a value. Successful page responses include these
timings in `metadata.calls`, including earlier failed attempts. If the worker
is killed before it can reply, only the parent process timings are available.

`effort=high` records the request. Check `reasoning_tokens` to see what
the server returned. The worker prefers a reported count. When reasoning
is visible but the server provides only total completion tokens, the worker
can estimate the count by subtracting the tokenized final JSON from the
total. This can include delimiters and stop tokens. The optional `/tokenize`
request sends only the final answer to the same server and runs no inference.
Its duration is recorded separately in `reasoning_probe_ms`.

For a response with Markdown, `markdown_chars` gives its length. A review
can report `review=unchanged`, `review=rewritten` or `review=retained_draft`.
For `decision=retained_draft fallback=truncated_response`, the page passed
using the original reading after the review ran out of tokens. A validation failure
includes a short reason such as `malformed_json`, `missing_markdown`,
`lost_text`, `short_reading`, `lost_value` or `unresolved_review`.

The log also shows the inspection counts and the `action` chosen after each
reading. Check `action=accept` on the first call to identify pages that
skipped review.
The page log's `decision` distinguishes a confirmed draft from a correction
or fallback. The `fallback` code explains why the worker kept all or part
of the original reading.
`risks` include small print and dense layouts. `discrepancies`
include differences between native text and Markdown. `failures` count
unusable readings or explicitly missing parts. After a follow-up,
`remaining` counts observations shared with the first inspection
and `new` counts observations first seen in the final reading. A dense layout can
remain visible after a successful correction. Use the page outcome to tell
whether the result was accepted.

The `coverage` counts break down the inspection by reason.
`span_mismatch` counts unmatched passages and `number_mismatch` counts
unmatched printed values. `ambiguous_format` means the separators may have
changed. Layout signals such as `unexplained_detail` can appear on a photo
or scan even when the reading is complete. Counts can overlap and cannot
establish accuracy on their own.

For comparisons across machines, run the same document and model from page
one. Compare the final `PDF reconstruction` log lines for `elapsed_ms`,
`usable_pages` and `ms_per_usable_page`. The gateway measures from upload
through completion, failure or cancellation. The average includes time spent
on failed attempts and counts only pages completed during this run. It is
unavailable until the first new page succeeds. Resumed pages are listed
separately.

### Debugging a remote PDF reading

Start with the `PDF page` log lines for the affected pages. These contain
counts and decisions. To inspect the actual model replies, start GPU tools
on the GPU host from the repository root with a private diagnostics directory.

```bash
PDF_RECONSTRUCT_DEBUG_DIR="$HOME/infumap-pdf-debug" ./tools/gpu/run.sh qwen35b
```

With just this setting, **Retry missing pages** writes a report for each
failed reading, fallback or page with warnings. Valid saved pages are
reused. Check the startup log for `pdf_prompt=5 reviewer=whole_page`,
`revision=visual_review_12 pdf_reasoning_effort=high` and the diagnostics warning.

To include **every new reading**, including clean and blank pages, use
a fresh directory for each run and set both variables on the GPU host.

```bash
PDF_RECONSTRUCT_DEBUG_DIR="$HOME/infumap-pdf-debug/run-01" \
PDF_RECONSTRUCT_DEBUG_ALL=1 ./tools/gpu/run.sh qwen35b
```

Check for `replay=1` and “All PDF readings, including clean successes” at startup.
Choose **ⓘ → Run high-quality extraction** or **Run again** on a completed
PDF to capture the whole document. A retry only captures pages read again.
`PDF_RECONSTRUCT_DEBUG_ALL=1` alone saves nothing.

**Treat reports as private document content.** The replay evidence includes
embedded text that may be hidden or obscured in the PDF. Capture covers every PDF
reconstructed by this service while enabled. Restart without both settings
to stop capture. Reports and any archives remain on the GPU host until
you delete them. Review and redact them before sharing.

#### Summarize or collect one PDF

In a second terminal on the GPU host, from the repository root, run

```bash
dir="$HOME/infumap-pdf-debug/run-01"
python3 tools/gpu/pdf_extract/summarize_reviews.py "$dir"
```

The summary omits document text. It lists each attempt, shows the
`failure_code` for rejected pages, flags missing coverage and repeated
pages, and totals calls and review costs. `reasoning_by_call` shows the
transcription first, then any review or reread. A bare number is reported,
`~` marks an estimate, `seen` means reasoning was observed without a count,
and `?` means unknown. A blank page has `-`. Check `decision` for each page.
`accepted_draft` skips review. `confirmed` means the review accepted the
original. `corrected` means it changed the Markdown. `retained_draft` and
`partial_correction` indicate fallback. Check the adjacent `fallback` code
and the skipped edits in the private report. A `?` means a measurement
was unavailable. Older reports may lack decisions and show separate
`blind` and `third_calls` counts. Worker time includes failed
attempts and divides by distinct pages accepted by the worker. It excludes
queueing, process startup, report writing and publication. Use the gateway
log above for end-to-end timing.

If the directory contains several PDFs, copy the 12 hex digits before
`-page-` from the page log's `debug=` filename. This is the start of the
PDF's SHA-256 hash. Replace the example prefix below to summarize one PDF
or bundle just its reports into one private archive for remote review.

```bash
prefix=fbb866ad7d90
python3 tools/gpu/pdf_extract/summarize_reviews.py "$dir" "$prefix"
(cd "$dir" && umask 077 && tar -czf "$prefix-reports.tar.gz" "$prefix"-page-*.json)
```

Each reading gets a unique owner-only JSON file, including on retries.
`debug=write_failed_PermissionError` indicates a write failure. An
interrupted worker may leave no report. Reports are capped at 4 MiB each.
Each reply and Markdown version is capped at 128,000 characters. Check
`truncated` for clipped or omitted fields.

#### Replay validation offline

Capture a run with both debug settings above before changing validation.
After a change, use the PDF service's Python environment from the repository
root. The service can be stopped. The replay reads local JSON files only and
needs no PDF, model, GPU or network connection. It leaves the reports,
checkpoints and published pages untouched.

~~~bash
pdf=tools/gpu/pdf_extract
dir="$HOME/infumap-pdf-debug/run-01"
"$pdf/.venv/bin/python" "$pdf/replay_reviews.py" "$dir"
~~~

Pass a single report path in place of the directory to inspect one attempt.
For a directory containing several PDFs, optionally append one PDF's
12-digit hash prefix. Each report counts once, including retries. Only
captured attempts appear in the totals. Use `summarize_reviews.py` to check
page coverage and recorded costs.

The command checks the saved model answers against the recorded text spans,
parser conflicts and layout measurements. It compares the recorded revision
with the current validator and prints changes from old to new without page
text. Markdown and warnings are compared before PDF link restoration.

- `same` and `changed` compare draft concern counts, review selection,
  decision, fallback, failure code, warnings and accepted Markdown.
  A changed decision can still be wrong. Inspect the PDF to judge accuracy.
- `needs_model` means a different follow-up, crop or set of review issues
  requires a new answer. A newly skipped review can be evaluated directly
  from the saved draft.
- `unavailable` flags missing or clipped evidence, unsupported reports or
  service errors. Earlier reports without a `replay` section contain only
  samples of the original evidence.
- `blank` identifies uniform pages that bypassed the model.

Replay holds the original readings and PDF evidence fixed. Changes to prompts,
models, rendering, native extraction or layout measurement need a fresh run
to evaluate their effects.

#### Inspect a review

- `summary` records the selected action and reasons, parser status,
  requested and actual crop, and review costs. Crop coordinates run from
  0 to 1000 from the top left. Costs sum calls after transcription,
  including rereads. Separate image token probes have their own timings.
- `metadata` contains individual calls, parser measurements and remaining
  warnings. `inspections.draft` follows the reviewer's issue IDs.
  `replies` holds parsed final answers, including proposed edits. Reasoning
  text and malformed or truncated replies are excluded.
- `recovery.edits` shows which local edits were applied or skipped.
  `missing_anchor` and `repeated_anchor` mean the original passage could
  not be identified uniquely. `overlap` and `dependent_edit` identify
  edits that could not safely be applied separately. `open_issues` links
  skipped changes to the draft inspection. Check `recovery.blocked` for
  required edits.
- Compare `markdown.draft` and `markdown.accepted` with the rendered PDF.
  `proposed` records the assembled correction when available, even if the
  worker went back to the draft. `candidate` is included when the reviewed
  text differs from the accepted version, including a rejected candidate
  or later hyperlink restoration.
  `change` compares the draft with the candidate before restoring links.
  `commentary_only` means only labelled visual observations changed.
  `substantive` includes edits elsewhere, even formatting.
- `resolved` counts signals that disappeared. Of the signals still present,
  `checked` counts explicit confirmations and `remaining` counts the rest.
  `new` counts signals first found on reinspection. These counts cannot
  establish correctness. Check clean pages too for missed relationships,
  errors introduced or corrected, and mistakes without warnings.

### Memory and time limits

Infumap runs one document at a time, up to 128 MiB and 2,000 pages.
The PDF service can retain four uploads at once, so allow up to 512 MiB
at the default upload limit for source bytes alone. Each page runs in a
separate worker. Allow extra RAM for the worker's PDF copy, decoded images
and encoded views (up to 2 MiB each before base64 encoding). Model weights,
the projector and the context cache occupy additional memory on the
[shared server](../image_extract/README.md#sharing-the-model-with-chat-and-pdfs).

The gateway caps each page response at 2 MiB and all buffered page responses
for one job at 32 MiB, including metadata. A page gets up to 15 minutes of
processing and a job up to 24 hours. Idle sources and uncollected results
expire after 30 minutes. For documents exceeding the limits, split the PDF
and submit the parts separately.

## Reconstruct a document

Send one PDF to the direct service to receive all pages in physical order.

```bash
curl -sS --fail-with-body -F 'file=@/path/to/slides.pdf' \
  http://127.0.0.1:8790/pdf-reconstruct
```

This synchronous request occupies the PDF worker until it finishes. Both
reconstruction endpoints bypass the gateway queue and leave Infumap's stored
text, chat and search unchanged. The document shares one conversion deadline
(one hour by default). Each page uses the same two-call limit and selective
review as the single-page endpoint. An unresolved missing panel,
unreadable page, model change or timeout fails the request without returning
partial Markdown. There is no checkpoint on this endpoint.

On success, `metadata.complete` is true. `metadata.page_stats` gives the
individual page results and `metadata.warnings` lists each warning with its
one-based page number.

## Native-only extraction

`POST /pdf-extract-native` accepts the same multipart `file` upload and returns
the same response shape as `/pdf-extract`. It runs a single native Docling pass
with OCR disabled and the full conversion deadline. It never calls the upload
endpoint's OCR fallback. Native layout and table reconstruction remain enabled;
image descriptions and other generative enrichments remain disabled.

This endpoint rejects native conversion failures, scans without usable text,
blank documents, unusable pages and native coverage warnings. A mixed document
is rejected when any page is identified as unusable, even if the ordinary upload
policy would accept its other pages. Unexpected OCR-derived parsed text is also
rejected by the native worker. Quality checks are heuristic and cannot establish
perfect extraction or identify every piece of text embedded in an illustration.

Document failures return HTTP 422 with
`error_code="pdf_native_text_unavailable"`. Password, corruption, conversion
timeout and unavailable-service errors retain their separate classifications.
Missing extraction diagnostics fail with HTTP 503 rather than accepting text
whose quality cannot be checked.

Successful responses include the following in `metadata.extraction`, alongside
the existing backend, version and page diagnostics:

```json
{
  "policy": "native_only",
  "policy_version": 1,
  "ocr_performed": false
}
```

Consumers requiring no OCR must discover `pdf_extract_native` and use its
dedicated endpoint. An older service without it cannot satisfy that requirement;
do not fall back to `/pdf-extract`, `/convert`, caption extraction or the existing
async job API. `/pdf-extract/jobs` continues to use the ordinary upload policy
and can perform OCR. A pre-existing PDF text layer may originally have been
produced by OCR; this endpoint guarantees that its own conversion performs none.

Discovery additionally advertises `policy="native_only"`, `policy_version=1`
and `request_deadline_header="x-pdf-request-deadline-unix-ms"`. Web fetch requires
these fields and sends an absolute Unix timestamp in milliseconds alongside
`X-Pdf-Conversion-Timeout-Secs`. Keep service/gateway clocks synchronized.
The optional absolute deadline covers upload, gateway lock waits, worker slot
waits and conversion: expired requests do not start a fresh conversion budget.
Missing deadline headers retain the existing endpoint timing behavior.

The gateway confirms the upstream worker advertises the same native policy and
deadline protocol before forwarding a bounded upload (129 MiB multipart limit).
Gateway and worker each admit at most two deadline-bearing native requests,
bounding upload buffers and returning HTTP 503 when busy. The gateway tracks
synchronous native operations through disconnect and holds the global
GPU lease while collecting their bounded response (32 MiB). The worker retains
its slot while a cancelled conversion thread reaches its own deadline and reaps
Docling. A native deadline overrun has a one-second backstop before the existing
stuck-worker cancellation/restart path. No native-only async job endpoint is
introduced. Existing `/pdf-extract` and `/convert` uploads retain their OCR fallback
and existing quality thresholds.

## Document errors

Password-protected PDFs return HTTP 422 with a structured terminal response:

```json
{
  "success": false,
  "error_code": "pdf_password_required",
  "error": "The PDF is password protected and cannot be processed without a password.",
  "metadata": {
    "error_code": "pdf_password_required"
  }
}
```

## Notes

- The `/pdf-extract` endpoint parses the multipart body directly from the
  request stream instead of using FastAPI `UploadFile`, so the service code
  can enforce its own upload size cap while reading the request.
- The service uses `pypdfium2` before conversion to identify password-protected
  and recognized malformed PDFs and return a stable terminal error.
- Docling workers own their temporary files and delete them after conversion.
- Because uploads stay in memory, the wrapper enforces an in-memory upload cap.
  The default is `134217728` bytes (128 MiB), configurable via
  `TEXT_EXTRACTION_MAX_UPLOAD_BYTES`.
- Native extraction and any OCR fallback share one
  `TEXT_EXTRACTION_CONVERSION_TIMEOUT_SECS` deadline (default 3600 seconds).
  Native extraction may use half of it; a worker that exceeds its share is
  killed and OCR runs in the remaining time. When the whole deadline expires,
  the running worker is killed and the service returns a terminal 422
  `pdf_conversion_timeout`; the service keeps running. Only if a conversion is
  stuck outside Docling for two minutes past the deadline does the service exit
  so that `run.sh` restarts it.
  A request may set its own deadline with the `X-Pdf-Conversion-Timeout-Secs`
  header. The GPU gateway sets it on every request it forwards, so the
  gateway's lock lease and this deadline always match.

Interactive API docs are available at `http://127.0.0.1:8790/docs`.

## Conversion

`app.py` owns HTTP uploads, request serialization, error responses, and the
conversion deadline. `extractor.py` owns routing between native extraction and
OCR. There is no backend selector in the public API.

`docling_backend.py` invokes `docling_worker.py` with the isolated Docling Python,
adding `--ocr` for the OCR pass. An invocation starts one worker, bounds its
lifetime with an explicit timeout, and reads its structured JSON result from a
temporary directory. A timed-out worker is killed and reaped. Each pass starts a
fresh Docling process; this isolates memory and failures but adds model startup
overhead.

Native extraction uses Groundwork's `tools/docling_extract/app.py` settings:

- native PDF text with OCR disabled;
- TableFormer V1, accurate mode, with cell matching;
- heading hierarchy enabled and parsed pages retained;
- code/formula enrichment, picture classification/descriptions, and chart
  extraction disabled;
- page, picture, and table image exports disabled.

The worker returns only what the service uses: Docling's package versions,
conversion status and errors, confidence report, input page count, the coverage
assessment, and the Markdown. The Docling document and parsed pages stay in the
worker. This is internal worker data, not an HTTP response or a persistent sidecar.
Partial/failed conversion statuses and mostly scanned or garbled documents
cause whole-document OCR fallback; the presence of a document alone does not mean extraction succeeded.
Groundwork's custom interpretation and rendering are not included.

### OCR Fallback

The OCR pass uses the same Docling settings with full-page OCR added, ignoring
any text layer:

- RapidOCR with its torch backend and the `TEXT_EXTRACTION_OCR_LANG` model
  (`english` by default). RapidOCR's own default is its Chinese model, which
  drops the spaces between English words, so the language is always explicit.
- On NVIDIA GPUs, Docling runs layout and OCR on CUDA. On Apple Silicon, the
  layout model uses the Apple GPU (MPS), with `PYTORCH_ENABLE_MPS_FALLBACK=1` so
  operations MPS lacks run on the CPU, while RapidOCR and table structure run on
  the CPU. RapidOCR can use MPS, but Docling runs OCR and layout in parallel
  threads, and two threads using MPS at once abort the worker in Metal.
  Otherwise everything runs on the CPU.
- Pages are converted in blocks of 10 using Docling's page ranges, and the
  worker logs progress with an estimate of the time remaining after each block.

There is no reliable text to assess OCR output against, so it is used as is
when Docling reports success or partial success. Every page gets a page section,
empty when nothing was recognized.

### Native Coverage Policy

Docling is used without OCR unless the document is mostly scanned or has an
unusable text layer. Mixed documents, searchable scans (which use their
existing text layer), and picture-heavy presentations all use native text;
text visible only in images is not extracted for them.

`docling_quality.py` rejects Docling's output when conversion reports errors or
a non-success status, source pages are missing or duplicated, cells come from
OCR, or page geometry is invalid. Otherwise each nonblank page is classified,
and the document goes to OCR when at least half of its nonblank pages are
unusable. A page is unusable when:

- it has no parsed page or no native alphanumeric text, yet does not render as
  blank at thumbnail resolution (a scan, drawing, or text outlined as paths);
- it has images and no native body text, with recognized headers and footers
  excluded so that a selectable stamp or footer does not count;
- images cover at least 65% of it and it has fewer than 200 native body
  characters, as on a scan with a small selectable text layer (divider and
  cover slides also match this, which is why it takes half of the pages);
- most of its words are garbled: unmapped glyphs that docling-parse writes as
  `GLYPH<...>`, glyph-name runs such as `/G12/G13`, or replacement, control,
  or private-use characters. A PDF whose fonts lack a usable Unicode mapping
  has no recoverable text layer, so mostly garbled documents need OCR.

Unusable pages in an accepted document keep whatever Docling exported for them,
except that garbled pages are left empty. Isolated `GLYPH<...>` placeholders,
such as unmapped bullet symbols, are removed from the Markdown. Pages whose
Markdown retains less than 80% of their native body characters are reported as
warnings; this indicates Docling dropped text but does not change the route.
The response metadata and log list unusable and warning pages.

Before export, a copy of the document is adjusted in two ways. Docling merges a
paragraph that continues onto a later page into one item, which page-filtered
export would place entirely on its first page; such items are split at the page
boundaries recorded in their provenance. Footnotes attached to tables and
pictures are detached, because Docling's Markdown exporter otherwise omits them.

Pages use Docling's Markdown serializer with HTML escaping and empty image
placeholders disabled, native text inside pictures included, and Infumap's
zero-based numbered page markers. The document is serialized in one pass and
each part is assigned to the page of its items, matching Docling's page-filtered
export without traversing the whole document once per page; a group such as a
list that continues onto the next page is split between the pages. Formula
enrichment is disabled, so formulas are exported as their native PDF text rather
than Docling's `<!-- formula-not-decoded -->` placeholder. Blank pages keep their
physical positions; an entirely blank PDF returns empty Markdown.

These are routing heuristics, not guarantees of correct reading order, tables,
or complete extraction. A text layer with wrong but valid-looking characters is
not detected, and a presentation where most slides are full-page images with
little text is treated as scanned. Thresholds have not been calibrated beyond a
small set of sample PDFs.

Logs and response metadata report `backend`, `fallback_reason` when relevant,
and Docling diagnostics/coverage under `docling`. Those diagnostics may change.
`metadata.extraction` is the stable summary Infumap records in the PDF's text
manifest:

```json
{
  "backend": "docling",
  "service_version": "0.4.0",
  "fallback_reason": null,
  "unusable_pages": [1, 4],
  "warning_pages": []
}
```

`backend` is `docling` for native text and `docling_ocr` for OCR. For OCR,
`fallback_reason` says why native text was not used, and the page lists are
empty because they describe native extraction. Extraction packages and OCR
settings are pinned, so `service_version` (`SERVICE_VERSION` in `extractor.py`)
identifies them too: bump it when routing, Markdown export, OCR settings or a
pinned extraction package changes. The OCR language is configuration, not part
of the version; it is in the `ocr` diagnostics and the log. Manifests written
before Marker was removed may have `backend` `marker`. Infumap does not
re-extract when the backend or version changes; use `infumap reprocess` for
one PDF or the extract command's `--overwrite` to re-extract existing PDFs.

Failures are routed so that only problems with the service itself are retried
promptly:

- Native extraction failing on a document falls back to OCR, with the reason
  logged. This includes worker crashes, unexpected exceptions, memory
  exhaustion, unusable results, and exceeding native extraction's share of the
  deadline.
- If OCR then fails on the document, the service returns HTTP 422 with
  `error_code` `pdf_extraction_failed`. Infumap lists the PDF as needing
  attention and does not retry it; `infumap reprocess --id <id>` tries again.
  This applies to every 422 with an `error_code`, since retrying would fail the
  same way.
- An upload larger than `TEXT_EXTRACTION_MAX_UPLOAD_BYTES` returns HTTP 413.
  Infumap records it as `pdf_too_large`, lists it as needing attention, and
  does not retry it.
- If the conversion deadline expires, the service returns HTTP 422
  `pdf_conversion_timeout`. Infumap lists the PDF as needing attention and does
  not retry it; `infumap reprocess --id <id> --pdf-conversion-timeout 4h` tries
  again with a longer limit.
- HTTP 503 means the service cannot convert anything right now: missing
  dependencies or models, failed model downloads, network or disk errors, or
  OCR running out of memory. Infumap retries these. At startup the service
  checks that the Docling worker's imports succeed, so a broken Docling
  installation stops the service rather than failing every PDF.
- Recognized password and corruption failures remain terminal document errors.

Infumap's later first-page image-caption fallback is unchanged.

### Groundwork Dependency Baseline

The following installed versions were recorded from Groundwork's local
`tools/docling_extract/.venv` on 2026-09-28. Its requirements file pins Docling
itself but leaves these extraction dependencies floating. Infumap pins them in
`requirements-docling.txt`:

| Package | Version |
| --- | --- |
| docling / docling-slim | 2.115.0 |
| docling-core | 2.95.0 |
| docling-parse | 7.17.0 |
| docling-ibm-models | 3.15.0 |
| pypdfium2 | 5.13.0 |

Groundwork's environment also used Python 3.14.4, Torch 2.14.0, Torchvision
0.29.0, and Transformers 5.16.1 on Linux. These are recorded for comparison,
not imposed on all platforms: the GPU launchers retain Python 3.10–3.13 support,
and Docling's macOS Transformers constraint differs. This is an extraction
package baseline, not a complete transitive dependency or model-weight lock.
The service environment pins the same PDFium version.

Dependency resolution was checked from Linux for Linux x86-64 and macOS ARM64
targets using Python 3.13 package constraints. No macOS installation or runtime
was exercised. Resolution does not establish conversion quality or runtime
compatibility; those require extraction runs on the target machine.

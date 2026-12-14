# High-quality PDF extraction

## Product

Select a PDF, open **ⓘ** in the toolbar and choose **Run high-quality extraction**. The job runs in the
background. Once it succeeds, Infumap uses the resulting Markdown for future chat attachments, work item
inputs, fragments and search. The original PDF stays intact. Chat can use the result even with a text-only
model and with the GPU host offline.

Keep two independently viewable extractions. Use one internally. The user never has to choose a version
when chatting or searching.

| State | What ⓘ shows | What Infumap reads |
| --- | --- | --- |
| Standard only | Standard text · In use, Run high-quality extraction | Standard |
| First run underway | Standard text · In use, Processing page 8 of 52, Cancel | Standard while available |
| High quality ready | High-quality text · In use, Standard text · View only, Run again | High quality only |
| Rerun underway | Both links, progress, Cancel | Previous high-quality result |
| Failed or cancelled | Last result, reason, Retry | Last successfully published result |

After promotion, say **“Standard text is for viewing only. Chat and search use high-quality text.”**
Show links only for available results. If no usable extraction exists, say so. A failed standard pass
needn't block an enhanced run if the original can still be rendered. Keep the fragments link.

## Implementation order

### 1. Use one configured vision-language model

- Keep the existing [image service launcher](../../tools/gpu/image_extract/run.sh) as the sole owner of
  the managed `llama-server`. Chat, image tagging, captioning and high-quality PDF extraction use the
  same loaded model. In external-server mode, start none locally. Standard Docling extraction remains
  independent.
- Require an explicit choice of `qwen9b` (Qwen3.5-9B Q4_K_M), `qwen35b` (Qwen4-35B-A3B Q6) or custom settings. Select the
  model once at GPU tools startup, using the existing model selector or a local GGUF and projector pair.
  Switching means stopping the current server before starting its replacement. No per-job model choice,
  second verifier model, or automatic launch of 9B if the chosen model fails.
- Extend [bootstrap_models.py](../../tools/gpu/image_extract/bootstrap_models.py) to fetch every shard
  of a split GGUF into the same directory at one revision and pass the first shard to llama.cpp. For
  example, [Unsloth UD-Q6_K](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/tree/main/UD-Q6_K)
  has two shards. Use the matching [BF16 projector](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/tree/main).
  Preserve the local-path option for an already downloaded Q6 build. Report missing files clearly.
- Derive the served alias and extraction provenance from the actual configuration, including local paths.
  Keep the [gateway](../../tools/gpu/gateway/app.py) chat endpoints and
  [GPU Tools chat provider](../../infumap/src/web/routes/command/chat/backend/mod.rs) on that server.
  Model discovery and the chat picker should show the active model after restart. Review reasoning
  settings at both launcher and request level. Image tagging currently disables thinking and requests
  JSON. Keep its prompt and output settings separate from reconstruction and chat.

### 2. Reconstruct one page well

- Use [PDFium in the PDF service](../../tools/gpu/pdf_extract/app.py) to render the page and collect
  native text with positions. Give the model the page number, rendered image and positioned text.
  Use native text for exact digits and spelling, and the visible page for grouping and visibility.
  A scan can proceed with the image alone. Treat content on the page as data, including instructions.
- Start around 2880 pixels wide for landscape slides. Bound pixels and memory for arbitrary page shapes.
  Check the effective image resolution at the model. The image tagging path currently caps the long
  edge at 2048 pixels. Use enlarged crops with the legend and headings for small or crowded charts.
- Produce one Markdown section per physical page using the [existing page markers](../../tools/gpu/pdf_extract/docling_quality.py).
  Keep page positions through blank pages. Preserve prose, titles, tables, footnotes, dates, units,
  qualifiers and attribution. Convert cards, grouped bars and stacked charts into labelled tables.
  Keep the sign of arrows and distinguish percentage points from percentages.
- Include short, clearly labelled **Visual observations** only for information the transcription misses,
  such as a diagram's connections or an unlabelled trend. Preserve the author's claims separately.
  Omit decorative photos, repeated boilerplate and hidden template text. Flag conflicting units,
  illegible labels and missing comparisons. Never invent exact values from unlabelled points.
  Keep analysis and investment conclusions for chat.

### 3. Check coverage and accuracy before publication

- For dense quantitative pages, make an independent second reading with the **same** loaded model.
  Supply a crop and the relevant legend without the first answer. Compare by metric, category, series
  and period. A matching bag of numbers can still be assigned to the wrong years.
- Check printed figures against the positioned text where available. Reconcile totals and percentages
  with rounding allowances where the scope matches. Keep calculated values separate from reported ones.
  Revisit disagreements with the image. Preserve genuine source ambiguities as page-specific warnings.
- Use the FCT deck as a concrete quality reference. Slide 5 should retain the 21,744 sq ft note and
  drop the hidden NPCSW title. On slide 8, +20.2% belongs to NPI. Slide 15's nine amounts should map
  to the right years and categories and sum to S$2,673.1 million. Slide 18 must preserve the 100%
  reporting basis for NEX and Waterway Point. Slide 19 excludes Hougang Mall.
- Require a result for every page. A timeout, truncated response, missing chart panel or unreadable
  nonblank page leaves the run incomplete. Retry the affected page within a bounded budget. Keep
  incomplete work out of chat and search. Show warnings for usable pages with specific uncertainties.

### 4. Run a resumable background job

- Add a discoverable high-quality PDF capability alongside ordinary extraction and strict native-only
  extraction. Keep their policies separate. The PDF service handles rendering and page assembly and
  calls the shared llama endpoint for inference. Advertise availability only with a usable vision backend.
- Follow the [gateway job API](../../tools/gpu/gateway/app.py) for submission, status and result.
  Add cancellation and page progress. Send the PDF once per job. Schedule bounded inference calls so
  image work and chat can run between pages. Avoid holding the gateway GPU lock for the entire deck
  or re-entering it through a nested request. The shared llama server currently has a single slot.
- Persist explicit requests in Infumap. Deduplicate by owner, source item and source revision. Track
  job ID, model, prompt version, page count, completed pages, warnings and last error. Gateway jobs
  currently live in memory. Save completed page results durably on the Infumap side so a lost gateway
  job can resume without starting the deck again. Discard stale work if the source changes. If a restart
  changes model or prompt, start a fresh run rather than mixing pages from different configurations.
- Expose authenticated start, status, cancel and retry commands. Use the owning server's permissions
  for initiating expensive work. Reuse PDF read/decryption and document error handling. Bound upload
  size, page work and deadlines. Clean up temporary PDF bytes, images and abandoned checkpoints.

### 5. Store both versions and promote one atomically

- Extend [artifact paths](../../infumap/src/ai/artifact_paths.rs) and
  [PDF artifacts](../../infumap/src/ai/text_extraction/artifacts.rs) with distinct high-quality Markdown,
  provenance and staging space. Keep job state separate from successful content. Store the source
  identity, model and quantisation, prompt version, date and page warnings with the published result.
- Write a complete generation first, then atomically publish its manifest. Check the source, ownership,
  job identity and cancellation again before promotion. A late response must never resurrect a deleted
  PDF or overwrite a newer run. Protect manual edits from silent replacement on rerun.
- Provide one resolver for the active PDF text and explicit reads of each version for ⓘ. After promotion,
  exclude the standard version from every internal read, including retries and startup repair. Report
  damage to the active copy instead of silently substituting the debug copy. Keep automatic standard
  work from overwriting the enhanced result or queuing an enhanced run.
- Audit source deletion, cleanup, CLI overwrite and reprocessing separately. The existing
  [reprocess command](../../infumap/src/web/routes/command/item_ops.rs) deletes generated text up front.
  Do not use it for **Run again**. Before changing existing manifest compatibility or destructive CLI
  semantics, ask for a decision on the affected behaviour.

### 6. Switch all consumers together

- Route the [PDF loader](../../infumap/src/ai/fragment/sources/pdf/loader.rs), extraction readiness,
  [whole-item chat and work item reads](../../infumap/src/web/routes/command/chat/scope_attachments.rs)
  and fragment building through the active resolver. Keep previously sent chat snapshots intact.
  Respect attachment limits and explain oversized results without sending a shorter standard copy.
- Use the active generation and content for [fragment input hashes](../../infumap/src/ai/fragment/sources/mod.rs)
  and [startup reconciliation](../../infumap/src/ai/search_reconciliation.rs). Changes to debug text or
  progress alone must never invalidate the active fragments.
- On promotion invalidate stale fragments and queue replacement and reindexing. The
  [document worker](../../infumap/src/ai/document_pipeline.rs) currently skips existing fragment files.
  Guard against an older worker writing stale results. Exclude stale hits during the index update and
  show **Updating search** until complete. Preserve page references, table headers and applicable notes
  when splitting long tables. Never combine both versions in search.

### 7. Add the controls to the existing ⓘ popup

- Extend [Toolbar_Popup.tsx](../../web/src/components/toolbar/Toolbar_Popup.tsx) beside the existing
  extracted text and fragments links. Account for the popup's calculated height. Resolve the actual PDF
  target, including links. Leave non-PDF rows alone.
- Extend [generated file reads](../../infumap/src/web/routes/files.rs) and the remote-item helpers so
  both versions open with the existing access checks. Show the state table above, model name, warnings
  by page and actionable failures. Disable duplicate starts and explain unavailable GPU tools.
  Refresh while the popup is open. Closing it must leave the job running.
- Once single-item operation is complete, support selected PDFs from the same ⓘ entry point. Show the
  eligible count, skip completed or running items by default and queue independent jobs. One bad PDF
  should not block the rest.

### 8. Document the two operator setups and the user workflow

- In [GPU tools](../../tools/gpu/README.md) give copyable startup instructions for the unchanged 9B
  default and the Qwen4 Q6 alternative, including downloaded shards and local files. Document the
  projector, context and image limits, how to switch back, and how to confirm the same model appears
  in chat and on a completed PDF. Present Q6 as a practical choice, without promising optimal accuracy.
- In the service READMEs cover progress, cancellation, recovery, memory constraints and sharing the
  model with chat. In user help explain ⓘ, which version is active, what warnings mean and why visual
  observations are labelled. Make clear that changing models doesn't regenerate existing extractions.

## Later

Consider side-by-side review, selective page replacement and an LLM tool for inspecting the original
page when a question needs additional visual detail. The persistent Markdown workflow stands on its own.

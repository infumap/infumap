# General-purpose high-quality PDF extraction

The [previous plan](../done/pdf_reconstruction.md) covered cost, retries,
publication and previews. This plan starts from prompt version 4 and job
protocol 2. Its goal is to preserve what a reader needs to answer questions
about an unfamiliar PDF, including which words, values and qualifications
belong together.

The [figure interpretation and review plan](pdf_visual_review.md) covers
the next improvements to layout, review decisions, warnings and diagnostics.

See [durable HQ Markdown and selective re-extraction](pdf_hq_storage.md)
for object storage, desktop status and model-initiated upgrades.

## What to keep

- One shared vision and chat model. Support both the 9B and 35B profiles.
- Skip inference for a uniform blank page. Normally read a page once. Allow
  one follow-up for a correction, an independent figure reading or recovery
  from an unusable response. A third call is reserved for reconciling complex
  figures after a blind second reading. Keep the existing page deadline.
- Keep the same reading policy across the page, document and background
  endpoints. Treat text, images, drafts and model responses as untrusted.
- Preserve owner previews, page warnings, cancellation, retry of missing pages
  and atomic publication. A failed page leaves later pages eligible for
  processing and the previous active text in use.
- Keep document names, industry vocabulary, example values and page numbers
  out of production rules. Examples belong in evaluation material.

## Implementation order

### 1. Separate reasons to look again from evidence of an error

Start in [page_review.py](../../tools/gpu/pdf_extract/page_review.py) and
[page_vision.py](../../tools/gpu/pdf_extract/page_vision.py). Today
`choose_review` both diagnoses a page and chooses a call. Running it again
after repair only blocks a result if it requests a full reread.

- Separate inspection of the Markdown from the choice of follow-up action.
  Record each concern with its reason, location when known and supporting
  evidence. Keep this internal initially. Preserve the existing reading
  decisions while separating the code.
- Distinguish a risk such as small text, a discrepancy such as a missing
  passage in the native layer, and a confirmed failure such as truncated
  output. A dense page stays dense after a perfect reading.
- Keep the original concerns available when inspecting a correction. Use
  [page metrics](../../tools/gpu/pdf_extract/page_metrics.py) to record
  counts, actions and costs without logging document content.

**Done when** the same inspection can run on a draft and a corrected page
without scheduling inference, and the caller can tell which issues remain.

### 2. Find discrepancies across the whole page

Improve [native hints and geometry](../../tools/gpu/pdf_extract/page_worker.py),
[coverage checks](../../tools/gpu/pdf_extract/page_review.py) and
[number handling](../../tools/gpu/pdf_extract/page_quality.py).

- Include the bottom margin and isolated digits. Use position, repetition
  and surrounding content to weigh their importance. Avoid spending a second
  call on every page number. A page read in isolation cannot establish that
  text repeats across the document.
- Compare nearby spans in reading order where reliable. A word appearing
  elsewhere on the page should not hide a missing sentence, repeated row or
  qualification. Accommodate wrapping, hyphenation and scripts without spaces.
  Treat hidden, duplicated or badly ordered native text as uncertain evidence.
- Preserve signs, separators, decimal position, percentages, units and nearby
  labels. Distinguish a changed value from an ambiguous formatting difference.
  Keep the printed form when the locale is unclear. Avoid guessing a locale
  or building dictionaries of currencies and industry terms.
- Collect visual reasons to look again even when the text layer is absent.
  Consider small print, multiple columns, dense layout, unexplained image
  regions and the model's own uncertainty. Give missing prose and missing
  values equal consideration.

**Done when** a misplaced sign, a missing clause and an omitted label can each
direct attention to the relevant region. A native mismatch alone cannot prove
that visible material is missing.

### 3. Replace the numeric inventory with general visual review and figure interpretation

Switch the review policy in [page_vision.py](../../tools/gpu/pdf_extract/page_vision.py)
and [page_review.py](../../tools/gpu/pdf_extract/page_review.py). Keep
[page_figures.py](../../tools/gpu/pdf_extract/page_figures.py) for visual
interpretation across domains. Remove the isolated v4 implementation when
the new reader and final validation ship together.

- Ask the first reader to preserve reading order and meaningful relationships,
  including lists, table headers, captions, diagram connections, form states
  and code indentation. Separate qualitative **Visual observations** from
  transcription. Keep the response small.
- Let the reader optionally identify uncertain regions with normalized page
  coordinates. Validate bounds and use native locations when available.
  Remove English direction matching. Ignore malformed optional coordinates
  and fall back to the full page when a location is unreliable.
- Choose the view with the best coverage of the concerns. For a local issue
  use an overview and a crop with enough context to see the relevant labels.
  For scattered issues or a poor first reading use a full-page view. Avoid
  cropping the middle of a scan solely because no coordinates are available.
- For a usable draft, give the reviewer the image, numbered draft and concerns.
  Ask it to check the visible evidence and return localized edits, specific
  uncertainties or unresolved omissions. Preserve unaffected lines. Check
  associations directly, even when all the words and digits are present.
  A reviewer shown the draft can repeat its mistakes. Describe this as a
  correction and measure how often it misses swaps.
- For complex figures, including diagrams without numbers, obtain an independent
  reading from images alone. Keep captions, labels, printed data and qualitative
  observations together. If the page also needs unrelated corrections, use the
  general correction path so those issues get attention within the budget.
- When the blind reading agrees with the draft, finish in two calls. Only when
  those figure readings need reconciliation, give both readings and the image
  to a third call. Preserve unrelated text. Require unresolved substantive
  disagreements to be reported. Measure how often equivalent wording triggers
  reconciliation and the additional time this costs.
- Reserve a fresh full transcription for an unusable draft. Never chain a
  review and a reread. Keep a useful draft intact if optional review hints
  are malformed.

**Done when** ordinary pages take at most two calls, and a third call can
only follow a blind complex-figure reading that needs reconciliation.
No path requires a subject-specific inventory.

### 4. Reconcile the result before saving it

Apply the same final checks to every path in
[page_vision.py](../../tools/gpu/pdf_extract/page_vision.py). Reinspect the
actual Markdown against the original concerns and check for new omissions
introduced by edits. Validate line references and preserve warnings for
unrelated passages. An empty edit list cannot resolve a known omission by itself.

| Final evidence | Outcome |
| --- | --- |
| Complete reading, including a confirmed blank or decorative page | Save in physical page order. |
| Only a layout risk remains, or the image explains a misleading native hint | Save without a spurious warning. |
| A localized uncertainty remains in otherwise usable content | Preserve the visible text, mark uncertainty inline where appropriate and show a specific page warning in ⓘ. |
| Material is missing, a substantive assignment remains disputed, or the result is unusable | Return a page failure with a useful reason. Continue the background pass and withhold publication. |

Keep [service validation](../../tools/gpu/pdf_extract/page_reconstruction.py) and
[Infumap checkpoint validation](../../infumap/src/ai/text_extraction/reconstruction.rs)
consistent. Preserve source, model, physical page, completeness and separator
checks. Keep semantic review in the worker. Never substitute standard text
for a failed reading.

**Done when** unresolved substantive failures cannot slip through because the
call budget ran out, and weak hints cannot cause an endless retry cycle.

### 5. Preserve context when splitting Markdown for search

Handle this separately from extraction so a search improvement requires no
new model calls.

- In [table splitting](../../infumap/src/ai/fragment/sources/pdf/tables.rs),
  prefer explicit Markdown references, adjacency and structure over English
  note labels. Avoid attaching an unrelated numbered list to every table
  fragment. Keep headers, row identity and applicable notes together.
- Review [prose splitting](../../infumap/src/ai/fragment/sources/pdf/splitting.rs)
  for scripts without whitespace and non-ASCII sentence boundaries. Preserve
  code blocks and indentation through [block parsing](../../infumap/src/ai/fragment/sources/pdf/blocks.rs)
  where the saved Markdown provides them.

**Done when** a retrieved fragment preserves the context needed to interpret
its content without changing the published Markdown.

### 6. Assess quality and cost across document types

Use the same representative pages before and after the change. Include prose,
multi-column reports, slides, scans, forms, diagrams, code, long tables and
non-English material. Keep some documents unseen during tuning. Use the FCT
deck as one example among several.

- Compare each result to the rendered page. Track missing passages, incorrect
  relationships, changed values, invented content, unnecessary warnings and
  blocked pages. Include pages the system accepted without review.
- Compare calls per page, image tokens, processing time per usable page and
  complete-document time. Separate queue wait, simple pages and dense pages.
  Compare each model profile against its own baseline on the same hardware.
- Judge the new review by errors corrected and introduced. A lower failure
  rate alone can hide silent losses. Investigate regressions across document
  types before adjusting thresholds. Keep simple pages on the one-call path.
- Update [user help](../../docs/chats.md) and the
  [GPU service guide](../../tools/gpu/pdf_extract/README.md) with the actual
  review behaviour, limits and meaning of warnings.

## Rollout decisions

Before changing versioned behaviour, confirm how to handle unfinished v4
requests, mixed service versions and clients reading the old verification
fields. Coordinate the new reading policy across the worker, gateway and
Infumap. Develop steps 2–4 together before enabling the new policy so partially
updated checks cannot mix results. Keep published text active. Confirm the
scope of any existing fragment rebuild separately before step 5.

## Later

- Specialized mathematical notation support, including structured equation
  transcription, alignment and verification. For now preserve legible notation
  as printed, flag uncertainty and avoid guessing. An equation alone should
  trigger neither an extra call nor a page failure.
- Broader language coverage in [standard Docling OCR](../../tools/gpu/pdf_extract/docling_worker.py).
  This is independent of the high-quality vision path.

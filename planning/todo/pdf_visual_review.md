# Improve high-quality PDF figure interpretation and review

Build on [general PDF reconstruction](pdf_reconstruction.md) and
[native text comparison](pdf_native_evidence.md). The goal is Markdown
that lets a reader answer questions about a page accurately, including
relationships conveyed only by the layout. Measure whether each review
corrects an error, adds useful information or introduces a new claim.

The [follow-up plan for figure evidence and failed edits](pdf_review_recovery.md)
uses the first complete set of step 8 diagnostics.

## Starting evidence

The 12 available debug reports from a 27-page presentation predate the
second native parser. They cover pages with warnings. They omit clean
successes, so use them to diagnose behaviour, not to estimate a typical
document's cost or error rate.

- All 12 received a draft-aware review. Seven contained complex figures.
  None received an independent figure reading. The initial inspections
  raised 294 `row_context` concerns.
- Review took 10m 36s of the 19m 06s spent in model calls. Five reviews
  left the Markdown unchanged. Seven only added visual observations.
- One draft invented an extra process step that survived review. Another
  page had a correct table until review added a false claim about scaling.
  None of the 19 warnings identified either problem.

## Constraints

- Keep the shared model, page deadline and inference limits. A uniform
  blank page needs no inference. Allow one follow-up per other page.
  Reserve a third call for reconciling a complex figure after a blind
  second reading.
- Use the same policy for individual pages, documents and background jobs.
  Preserve standard extraction, PDFium rendering, optional native evidence
  from both parsers, link restoration, checkpoints and atomic publication.
- Keep the protections against missing passages, dropped values, repeated
  rows lost during repair and unresolved substantive disagreements.
  Two parsers can agree on invisible or incorrect embedded text.
- Use general layout and content evidence. Keep document names, industry
  vocabulary, example values and page numbers out of production decisions.

## Implementation order

### 1. Stop constructing false rows across unrelated content

Start with [PDFium positions](../../tools/gpu/pdf_extract/page_worker.py),
[Docling word cells](../../tools/gpu/pdf_extract/docling_words.py),
[native matching](../../tools/gpu/pdf_extract/page_native.py) and
[layout grouping](../../tools/gpu/pdf_extract/page_layout.py).

- Retain text direction through coordinate conversion and matching. Separate
  the rotation of the page from the orientation of text within it. Keep
  vertical captions and margin text readable in their own direction.
- Use local baselines, persistent gutters, whitespace and repeated alignment
  to distinguish prose columns, independent panels and plausible table rows.
  Make `_span_gaps` request a row check only where there is evidence the
  cells belong together. Keep individual text and number checks elsewhere.
- Inspect split decimals, signs and ranges in context. Preserve punctuation
  and repeated values. Never join neighbouring numeric cells solely because
  concatenating their digits makes a mismatch disappear.

**Done when** a rotated margin cannot become part of a horizontal data row,
parallel prose does not generate a concern per line, and swapped or missing
table cells remain eligible for review, including with PDFium alone.

### 2. Give complex figures an independent reading

Separate the reasons recorded by [inspection](../../tools/gpu/pdf_extract/page_review.py)
from those that determine `choose_review`. Apply the decision in
[the reader](../../tools/gpu/pdf_extract/page_vision.py).

| Strongest evidence | Action |
|---|---|
| Unusable first reading or possible false blank | Reread the full page. |
| Confirmed omission outside a figure or competing native values requiring explicit resolution | Check the draft and the image together. Include the figure checks in that review. |
| Complex figure with only weak unrelated layout concerns | Read the figures independently from the image. |
| Material disagreement after an independent reading | Reconcile both readings against the image within the existing third-call allowance. |

- Keep the blind call free of the draft, parser hints and proposed answers.
  Preserve the overview when using a crop. Record the specific reason when
  a complex figure takes the draft-aware path.
- Compare what each reading actually assigns to labels, groups and arrows.
  Treat superficial formatting changes as equivalent only when the content
  and relationships are demonstrably preserved. Reconcile uncertain matches.

**Done when** a weak concern outside a diagram cannot veto its independent
reading, and a genuine unrelated omission still receives explicit attention.

### 3. Capture useful visual information in the first reading

Update the initial and reread instructions in
[page_vision.py](../../tools/gpu/pdf_extract/page_vision.py) and shared
[figure guidance](../../tools/gpu/pdf_extract/page_figures.py).

- Ask for each substantive visual's printed content and any additional
  meaning conveyed by position, grouping, direction, marks or colour.
  Put this information beside the relevant passage in the first draft.
- Tie spanning labels to the items they cover. Trace connectors from their
  source to the arrowhead and distinguish branches, merges and annotations.
  Keep series, units, qualifications and dates attached to the right values.
- Allow a complete table or labelled sequence to stand alone when it
  captures the visual fully. A missing observations heading alone is not
  grounds for another call. Describe relevant photographs in plain text
  without fabricated Markdown image destinations.

**Done when** a reader of the first draft can recover which items share
a status, where a process branches or converges, and which series a value
belongs to, without relying on commentary added later.

### 4. Keep commentary grounded in the page

Apply the same rules to transcription, independent reading, repair and
reconciliation. Inspect the prompts and `FigureReading.needs_reconciliation`
in [page_figures.py](../../tools/gpu/pdf_extract/page_figures.py).

- Separate the author's statements from model observations. Describe
  visible relationships concisely. Leave calculations, causal explanations
  and projections to the downstream chat unless printed on the page.
- Distinguish plotted observations from axis limits, uneven category
  intervals from changes in rate, and captions from extra process stages.
  Preserve explicit cut-off dates and avoid unsupported numerical precision.
- Require reviewers to check new claims against the image and the rest of
  the Markdown. Remove unsupported commentary when the underlying content
  is intact. Flag an unclear relationship and retain the failure path for
  unresolved substantive conflicts.

**Done when** review can keep a correct table unchanged without inventing
a trend, and the observations cannot silently contradict the process steps
or group assignments in the body.

### 5. Reduce repetitive review output

Revise `review_issues`, `review_context`, the repair prompt and `repair`
together in [page_review.py](../../tools/gpu/pdf_extract/page_review.py).

- Group correlated hints about one passage or region before applying the
  issue limit. Give priority to omissions, disputed values and assignments.
  Preserve distinct repeated occurrences and a mapping to original concerns.
- Ask for an unchanged decision when the draft is already correct. Request
  brief evidence only for issues that need it. Avoid generating the entire
  draft again or quoting the same passage for each weak layout concern.
- Keep exact restoration quotes for explicit omissions, evidence for
  disputed removals and image-based resolution of figure disagreements.
  A generic acknowledgement must never clear these checks.

**Done when** routine reviews return compact decisions, repeated hints no
longer elicit repeated paragraphs, and material changes still pass the
existing loss and completeness checks.

### 6. Make warnings actionable

Follow the data from [Reading and Region](../../tools/gpu/pdf_extract/page_quality.py)
through `_reading_concerns`, `repair` and `final_warnings` in
[page_review.py](../../tools/gpu/pdf_extract/page_review.py).

- Distinguish figure inventory, areas worth checking, resolved observations
  and genuine uncertainty. Make the distinction explicit in the prompts
  and parsing logic. A region description by itself establishes no error.
- Keep verification explanations and harmless native differences in
  diagnostics. Preserve explicit unresolved warnings through an unchanged
  review. Never discard a warning based on a list of phrases.
- Combine duplicate warnings about the same problem. Give the reader
  a location and what to verify. Retain local uncertainty markers and
  block publication when a substantive omission remains.

**Done when** a successful confirmation and a list of photographed objects
produce no owner warnings, while a disputed value or unreadable label is
still easy to locate in the PDF.

### 7. Avoid unnecessary reviews of decorative photographs

Use the first reading's visual classification alongside
[layout signals](../../tools/gpu/pdf_extract/page_layout.py) in
[review selection](../../tools/gpu/pdf_extract/page_review.py).

- Treat dense edges, texture and apparent small print inside a decorative
  photo as weak evidence. Keep checking text, numbers and unexplained
  regions outside the photo. Distinguish a decorative image on a page
  with substantive text from a wholly decorative page.
- Preserve review for scans, text embedded in photographs, relevant
  photographic evidence, unclear captions, diagrams and charts. Never
  infer decoration from a low native word count or page position alone.

**Done when** a clear title with a decorative photo can finish in one call
and an image-heavy page with missing substantive information still receives
the appropriate follow-up.

### 8. Capture successful readings and evaluate the changes

Extend [page diagnostics](../../tools/gpu/pdf_extract/page_debug.py) and
[timing summaries](../../tools/gpu/pdf_extract/page_metrics.py).

- Keep ordinary logs content-free. Extend the existing opt-in debug facility
  with an explicit choice to include clean successes. Keep reports private
  on the GPU host, with bounded content and unique names for retries.
  Diagnostic failures must not change extraction results.
- Record the reading policy, parser status, selected action and reason,
  crop, calls, token counts, timings, resolved concerns and remaining
  warnings. Distinguish substantive corrections from commentary-only changes.
  Document how to collect a single document's reports for remote review.
- Compare the current dual-parser baseline and revised reader on the same
  pages, model profile and hardware. Include clean successes, unrelated
  documents and unseen examples of prose, tables, figures, scans and photos.
  Compare draft and final output separately against the rendered source.
- Report errors corrected and introduced, missed relationships, useful
  warnings, unflagged mistakes, calls per page, review tokens and time per
  usable page. Check whether more blind readings increase third calls.
  Update the [GPU guide](../../tools/gpu/pdf_extract/README.md) and
  [user help](../../docs/chats.md) to reflect observed behaviour.

**Done when** a remote run can explain why any selected page took its path,
including one that finished without warnings, and accuracy and cost can be
compared without selecting only problematic pages.

## Rollout

Keep the current dual-parser baseline available for comparison before
changing review behaviour. Coordinate steps 3–4 so all reading paths use
the same evidence rules. Coordinate steps 5–6 so abbreviated verification
cannot clear unresolved issues. If a step requires changing prompt identity,
saved checkpoints, the service protocol or client-visible metadata, confirm
compatibility and retry behaviour before making that change.

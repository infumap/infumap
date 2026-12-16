# Simplify high-quality PDF review

Follow up on [figure review](pdf_visual_review.md) and
[recovery](pdf_review_recovery.md). Make the Markdown useful for answering
questions about unfamiliar PDFs. A page can pass validation and still give
the reader the wrong answer.

Steps 1–5 are implemented as `visual_review_5`. Step 6 is pending manual
evaluation on the GPU host. Use the [remote diagnostics guide](../../tools/gpu/pdf_extract/README.md#debugging-a-remote-pdf-reading)
to capture a fresh set of reports.

## Starting point

In the first complete set of 27 reports, 18 pages were accepted. All nine
blind figure readings led to a third call. Seven of those nine pages failed.
Those figures describe an earlier reader. On the latest retry the owner
reports that most retried pages are still becoming unresolved. The final
counts and causes for that run are unknown. A retry samples the difficult
pages and cannot tell us the failure rate for the whole document.

Keep commit `bd28a9d7` (`visual_review_4`) and its existing private reports
as the comparison point. Use the summary's failure codes and a few private
reports to distinguish missing content, rejected evidence, bad edits and
service errors when available. The remote reports are not a prerequisite
for starting step 1. Avoid adding a production switch to maintain two readers.

## Reading policy

| Page | Action | Model calls |
|---|---|---|
| Uniform blank confirmed by rendering | Return a blank page | 0 |
| Usable reading with no material concern | Accept the draft | 1 |
| Complex figure or a specific concern worth checking | Review the image and draft together | 2 |
| Unusable first reply or possible false blank | Read the whole image again | 2 |

Give the model responsibility for interpreting the image. Use code to
verify the response structure, apply edits safely, catch demonstrable loss
and preserve reported uncertainty. Keep PDFium, Docling, the shared model,
image sizes, available crops and deadlines fixed during the comparison.
Keep standard extraction, link restoration and atomic publication unchanged.

## Implementation order

### 1. Replace blind comparison and reconciliation with one visual review

Start in [page_vision.py](../../tools/gpu/pdf_extract/page_vision.py),
[page_figures.py](../../tools/gpu/pdf_extract/page_figures.py) and
[page_review.py](../../tools/gpu/pdf_extract/page_review.py).

- Route complex figures through the existing two-call `repair` path. Keep
  the full-page overview when including a detail. Give the reviewer the
  draft, the image and a short list of concrete concerns.
- Ask the reviewer to trace visible relationships from the image before
  deciding whether to keep the draft. Check arrowheads, group boundaries,
  legends, series, units and qualifications where relevant. Explicitly
  allow a correct draft to stand without additional commentary.
- Remove the blind request, third call, mechanical passage comparison,
  numbered figure disputes and per-claim evidence requirements together.
  Remove the matching vocabulary and quote-count checks. Keep the separate
  safeguards for missing source content, disputed removals and native values.
- Update affected diagnostics in the same change. Record the actual action,
  call count and reason. Use a distinct diagnostic revision for comparison.

**Done when** a complex diagram gets a direct image review, equivalent
descriptions require no arbitration, and a substantive conflict that the
reviewer cannot settle still leaves the page unresolved.

### 2. Remove numeric interpretation of generated prose

- Retire `page_quantities.py`
  and its use in review selection, commentary removal, warnings and loss
  exceptions. Avoid inferring a relationship from nearby Markdown blocks,
  English phrasing or a list of graphical symbols.
- Keep one concise instruction across reading and review. Prefer printed
  labels and values, preserve ranges and qualifiers, and avoid estimating
  figures already given explicitly. Preserve useful relationships the
  printed values alone do not convey.
- Retain deterministic comparisons of printed values and occurrences.
  Keep model commentary separate when checking source losses so it cannot
  hide a missing row or prevent removal of a mistaken estimate. Require
  the source passage to survive. Leave ambiguous visual assignments to the
  image reviewer and surface unresolved uncertainty.

**Done when** code cannot delete text or reject a page because it inferred
what a sentence meant. Lost printed values and rows still receive scrutiny.

### 3. Separate a failed review from an unusable reading

Simplify [page_edits.py](../../tools/gpu/pdf_extract/page_edits.py) and the
final decision in [page_review.py](../../tools/gpu/pdf_extract/page_review.py).

- Capture the draft's outstanding concerns before review. Preserve the
  original Markdown until a replacement has passed final validation.
- Use a small response format for an unchanged draft, a correction or
  incomplete content. Keep exact local edits and full-page replacements.
  Match edits against the original once. Preserve independent corrections
  when an unrelated edit cannot be placed safely.
- Remove the English word list for deciding whether an edit is optional.
  Use the purpose of the review, explicit outstanding concerns and what
  actually changed. Never treat a heading or a model flag alone as proof
  that information is disposable.
- Apply the decision table below to the assembled result. Preserve earlier
  warnings and recheck any fallback. Keep cancellation, infrastructure
  failures and deadlines on their existing paths.

| Situation | Outcome |
|---|---|
| Complete draft, failed optional enhancement, no material issue outstanding | Keep the sound draft or verified independent edits. Record the fallback privately. |
| A local detail remains uncertain | Keep the passage with a located warning and preserve any uncertainty marker. |
| A proposed correction drops source content | Reject that correction. Return to the draft only if it independently satisfies the outstanding requirements. |
| Missing material, unresolved substantive relationship or no usable reading | Keep the page unresolved and identify the reason. |

**Done when** a failed optional enhancement cannot sink a sound page, and
fallback cannot silently clear a genuine omission or disputed assignment.

### 4. Make second calls selective

- Change `choose_review` after the new review path is in place so that the
  effect of changing call frequency can be measured separately.
- Keep complex visuals, explicit omissions, competing printed values and
  concrete signs of missing content eligible for review. Use a full reread
  for an unusable response or suspected false blank.
- Treat weak layout signals such as density or small print as supporting
  information. Avoid automatic review based on texture, a figure inventory
  entry or a long list of hints alone. Keep checking scans and embedded
  text. Do not infer page importance from its number or document type.

**Done when** a complete ordinary page can finish in one call, while an
unlabelled diagram with important connections still receives visual review.

### 5. Finish cleanup and make remote results easy to interpret

- Remove unused prompts, helpers, imports and obsolete diagnostic fields
  as each path disappears. Check the direct page, whole-document and
  background paths for consistent results.
- Keep private draft, proposed correction where available, accepted
  Markdown, skipped edits, warnings and failure reasons. Show the actual
  decision in [summarize_reviews.py](../../tools/gpu/pdf_extract/summarize_reviews.py),
  including whether the draft was retained after a failed review. Keep
  document content out of ordinary logs and summaries.
- Update the [GPU guide](../../tools/gpu/pdf_extract/README.md) and
  [chat help](../../docs/chats.md) to describe the resulting behaviour.
  Keep historical reports distinguishable by revision.

**Done when** a remote summary explains each path and its cost without
requiring someone to paste a separate JSON file for every page.

### 6. Compare accuracy and cost on unfamiliar documents

The owner will run the manual evaluation on the GPU host. Use a fresh
private report directory for each revision. Keep hardware, model profile
and source files fixed. Use a retry for a quick recovery check if eligible.
Compare complete runs from page one for overall accuracy and cost.

- Include the original presentation alongside unrelated presentations,
  statements, prose, manuals, papers and scans. Set aside unseen documents
  before tuning. Include both clean pages and failures.
- Choose source-based questions before examining the generated answers.
  Check labels, amounts, units, row associations, branching diagrams,
  captions and uncertainty against the rendered pages. Judge draft and
  final Markdown separately. Look specifically for a reviewer repeating
  an incorrect draft because it saw that draft first.
- Compare usable pages, complete publications, errors fixed and introduced,
  unflagged material errors, useful warnings, fallbacks, calls per page,
  review tokens and end-to-end time per usable page. Distinguish failed
  inference from rejected content. Record sample sizes and unknowns.
- Prefer the simpler path if it preserves material accuracy across the
  sample. A higher acceptance rate alone is insufficient. Reconsider a
  selective independent reading only if unrelated examples show a recurring
  error that direct review misses and independent reading actually corrects.

**Done when** the comparison shows where review improves the answer a
reader gets, where it causes harm, and what the extra inference costs.

## Rollout

The proposed actions already exist in the [GPU worker response checks](../../tools/gpu/pdf_extract/page_reconstruction.py)
and [Infumap validation](../../infumap/src/ai/text_extraction/reconstruction.rs).
Changing which actions new requests take does not require deleting the
validation paths used by saved pages. Confirm any compatibility decision
about prompt identity, saved checkpoints, retry behaviour, job protocol or
public metadata before changing it. Do not republish or reprocess existing
PDFs as a side effect of this work.

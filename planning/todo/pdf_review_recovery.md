# Recover useful PDF readings when review fails

Continue with [Simplify high-quality PDF review](pdf_review_simplification.md).
It replaces the approach below for future work. Keep this plan as a record
of the recovery changes and the evidence that motivated them.

Follow up on [visual review, step 8](pdf_visual_review.md#8-capture-successful-readings-and-evaluate-the-changes).
Preserve useful figure interpretation while preventing a failed optional
edit from discarding an otherwise complete page.

## What the first full run established

The worker accepted 18 of 27 pages. All nine independent figure readings
led to a third call. Seven of those reconciliations and one ordinary repair
failed figure validation. The other repair failed to locate an edit.

All nine failed replies supplied an array of evidence objects. The validator
requires a single object, so it rejected eight replies before examining any
individual quote. The ninth failed earlier during edit application.
Accepting arrays alone could admit incorrect claims. One reviewer described
a grid using counts that contradicted the printed breakdown and repeated
the error in its evidence.

Keep these examples as evaluation material. Use general document structure
and evidence throughout the implementation. Keep the model, rendering,
blind figure reading, call budget and atomic publication unchanged.
Confirm any decision about prompt identity, existing checkpoints, retry
behaviour or public metadata before changing it.

## Implementation order

### 1. Read multiple pieces of figure evidence

Start in [page_review.py](../../tools/gpu/pdf_extract/page_review.py)
with `_proof`, `Correction`, `repair` and `final_warnings`.

- Normalize a single figure evidence object or an array into a bounded
  collection. Preserve each quote and visual explanation separately.
  Keep the separate formats for issue checks and removal evidence intact.
- Validate each entry independently. Distinguish missing evidence, malformed
  entries, unmatched quotes and insufficient explanations in the private
  [page report](../../tools/gpu/pdf_extract/page_debug.py). Include the
  failure code in [the summary](../../tools/gpu/pdf_extract/summarize_reviews.py).
  Keep quotes and page text out of ordinary logs and summaries.
- Keep the existing content checks in this step. Never use a nonempty
  array or one valid entry as blanket approval for all figures.

**Done when** the report explains which entries were usable and why the
others failed, including for a single-entry array.

### 2. Tie evidence to the claim it supports

Update the repair and reconciliation prompts and their validation together
in [page_review.py](../../tools/gpu/pdf_extract/page_review.py). Follow
the decision through [page_vision.py](../../tools/gpu/pdf_extract/page_vision.py).

- Request an array with a short exact quote and a concrete visual detail
  for each disputed relationship or new observation. Show an unchanged
  reconciliation with evidence. Keep a plain unchanged reply available
  for routine checks without disputed claims.
- Match each quote to the relevant candidate passage or figure. Use local
  context to distinguish repeated labels. Require coverage of each material
  disagreement, including when the reviewer keeps the draft.
- Replace the two-new-words rule for figure evidence with checks for an
  identifiable claim and supporting detail. Reject empty answers, simple
  echoes and unresolved uncertainty. Keep the existing protections for
  restoration, removal and native conflicts separate.

**Done when** a concise confirmation can support a correct arrow or series
assignment and evidence for one panel cannot settle a different panel.

### 3. Check visual claims against printed data

Update [shared figure guidance](../../tools/gpu/pdf_extract/page_figures.py),
[transcription](../../tools/gpu/pdf_extract/page_vision.py) and final review.

- Prefer explicit printed values and their labels, units and qualifications.
  Avoid redundant estimates from counting marks or measuring bar heights
  when the figure already prints the breakdown.
- Ask the reviewer to check numeric commentary against the corresponding
  table, caption or legend, including commentary inherited from the draft.
  A reviewer repeating its own claim supplies no independent confirmation.
- Check clear contradictions where the category, quantity, scale and
  units can be matched reliably. Keep ranges, rounding and inequality signs.
  Avoid comparing unrelated numbers across a page. Pass conflicts to the
  final decision with the affected passage identified.

**Done when** a contradictory estimate cannot silently override a printed
breakdown and a useful visual relationship absent from the labels survives.

### 4. Isolate ambiguous local edits

Revise `_apply_edits` and `repair` in
[page_review.py](../../tools/gpu/pdf_extract/page_review.py).

- Locate all edits against the original draft. Distinguish missing anchors,
  repeated anchors and overlaps. Never guess which occurrence to replace.
- Separate independent, uniquely located edits from ambiguous or dependent
  edits. Preserve the original passage where a proposed change cannot be
  applied safely. Record skipped edits and the concerns they leave open.
- Recheck the assembled candidate. Evidence for a skipped change cannot
  clear an omission, uncertainty marker or disputed value. Keep a page
  unresolved if the skipped change was needed for completeness.

**Done when** a failed optional annotation cannot invalidate an unrelated
valid correction or silently leave a required correction marked complete.

### 5. Decide when the draft is safe to keep

Bring the previous steps together in `repair`, `final_warnings` and the
[reader](../../tools/gpu/pdf_extract/page_vision.py). Use the same final
checks for ordinary repair and reconciliation.

| Evidence after review | Outcome |
|---|---|
| Unsupported optional commentary can be isolated | Omit it and retain verified content. Record the reason privately. |
| An optional edit failed and the original passage remains sound | Keep the original passage and any independent verified edits. |
| A local detail remains uncertain but the page is usable | Preserve the uncertainty and give a specific, located warning. |
| Required material is missing or a substantive relationship remains disputed | Keep the page unresolved with a specific reason. |

Reinspect the actual Markdown after any fallback. Preserve printed text,
numbers, repeated rows, previous warnings and useful figure relationships.
An observation may be the only place a diagram's meaning is recorded.
Never infer that it is optional from its heading alone.

**Done when** a rejected photo description can leave a usable page, while
an unresolved arrow direction, series assignment or missing row still blocks it.

### 6. Evaluate recovery and accuracy on the remote GPU host

- Keep the original reports. Use a separate capture directory for the
  revised reader. If checkpoints remain eligible, **Retry missing pages**
  gives a quick assessment of the nine failures. Use **Run again** on a
  completed PDF for a full comparison, including previously clean pages.
- Compare the draft, reviewed candidate and accepted Markdown against the
  rendered source. Count recovered pages, incorrect claims accepted,
  correct relationships lost, useful warnings and remaining failures.
  Include unrelated documents with charts, diagrams, photos and tables.
- Compare calls per page, blind readings leading to a third call, review
  tokens and time per usable page. Keep review frequency and model tuning
  for a separate decision once the accuracy trade-offs are known.

**Done when** the comparison distinguishes correct recoveries from pages
that merely passed validation and explains the remaining failures.

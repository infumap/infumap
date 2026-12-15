# Two native text parsers for high-quality PDF extraction

Use the page image as the authority for visible content. PDFium and
`docling-parse` interpret the same embedded layer, so even agreement can
reflect hidden text or bad OCR. Neither parser can read a scan without
a text layer. Keep the standard Docling conversion independent.

## 1. Read one physical page with both parsers

Keep PDFium for rendering, character positions and links. On a nonblank
page run the pinned `docling-parse` in the existing Docling environment.
Request word cells only. Avoid OCR, model loading, re-rendering and
intermediate files. Bound the work within the page deadline. Isolate
native crashes and retain PDFium evidence if the second parser fails.

## 2. Align the evidence

Convert both sets of boxes to the full rendered page coordinates. Check
the crop, rotation, scale and alignment before comparing. Match locally
and allow different word boundaries. Preserve repeated values in different
locations, signs, decimal places, units and column boundaries. Bound
the comparison cost on pathological pages.

## 3. Produce one set of hints

Use one copy of agreed text. Prefer a clean reading to broken glyphs.
Keep plausible single-source words, subject to visual checks. Treat
conflicting numbers and ambiguous splits as locations to check against
the image. Avoid guessing a winner or feeding two transcripts to Qwen.
Keep the hint budget and use the same evidence for coverage checks.

## 4. Review consequential differences

Check corroborated values and repeated occurrences during the existing
page inspection. Route material conflicts to visual review. Ignore
harmless word splits and avoid requiring both conflicting readings in
the output. Retain the existing inference limits and loss checks.
Preserve the v5 saved page contract, owner previews and retry policy.

## 5. Make the result observable

Report parser status, elapsed time, agreement, additions and conflicts
without document text in normal logs. Keep detailed evidence in opt-in
debugging only. Document fallback and how to tell whether both parsers
contributed. For subsequent evaluation compare page latency, correction
frequency and fidelity on unrelated documents, including repeated table
values, columns, scans, hidden layers, rotated pages and malformed PDFs.

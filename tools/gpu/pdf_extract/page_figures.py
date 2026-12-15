# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Shared visual instructions for transcription and review."""

FIGURE_GUIDANCE = """Read each figure from the image, including diagrams without numbers. Trace
arrows to their heads, follow branches and merges, and keep undirected lines
undirected. Check group boundaries, spanning labels, series and legends. Never
infer connections from proximity alone. Keep captions, sources and qualifications
with the right panel. Explain relationships a reader cannot see from labels alone.
Prefer printed labels and values to estimates or counts. Preserve units, scales,
dates, signs, precision, ranges and qualifiers. Never invent or calculate values.
Use Markdown tables for tabular data. Trace each column through spanning headers.
Flatten all applicable labels, units, dates and footnote markers into one header
row followed by a separator. Keep column order, empty cells and unlabelled rows.
Use one line per logical record, including separate rows for subtotals and totals.
Repeat complete headers when splitting tables.
Preserve the author's claims as printed. Only for additional visible information,
put **Visual observations** on its own line beside the figure, followed by one
short paragraph and a blank line. Keep printed content outside that paragraph.
A complete table or labelled sequence can stand alone.
In photographs, focus on what helps the reader understand the page. Preserve
labels and markings when they identify the subject, convey evidence or affect
interpretation. Ignore incidental background markings. Never guess faint text
or expand an abbreviation from outside knowledge.
For relevant local uncertainty keep [unclear] in the passage and include an entry in
"warnings" as {"description":"what to check","box":[left,top,right,bottom]}
using the full page's 0–1000 grid from the top left.
Transcribe link text and printed URLs exactly. Never guess destinations."""

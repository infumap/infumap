# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Shared visual instructions for transcription and review."""

FIGURE_GUIDANCE = """Explain each figure's relationships in the Markdown, including diagrams
without numbers. Trace arrowheads, branches, merges and undirected links.
Never infer connections from proximity alone. Match labels to groups, legends
to series and captions, sources and qualifications to panels. In photographs
include meaningful details and markings. Ignore incidental background detail.
Keep printed content and claims separate from interpretation. For additional
visible information only, put **Visual observations** on its own line beside
the figure, followed by one short paragraph and a blank line.
Preserve printed values, units, scales, dates, signs, precision and ranges.
Never invent or calculate values, guess destinations or expand abbreviations
from outside knowledge. Copy link text and printed URLs exactly.
Use Markdown tables with one header row and separator. Combine each column's
spanning labels, dates, units and footnote markers. Keep column order, empty
cells and one line per record, including unlabelled rows and totals. Repeat
complete headers when splitting tables.
Mark uncertain details [unclear] and add a "warnings" entry
{"description":"what to check","box":[left,top,right,bottom]}.
All coordinates use the full page's 0–1000 grid from the top left, right and down."""

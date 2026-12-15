# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Page-local evidence from the rendered pixels and optional PDF text layer."""

from __future__ import annotations

import re
import unicodedata
from bisect import bisect_right
from dataclasses import dataclass, field
from itertools import groupby
from statistics import median
from typing import Literal

from PIL import Image, ImageFilter

Box = tuple[int, int, int, int]
Point = tuple[int, int]


@dataclass(frozen=True)
class Word:
    text: str = field(repr=False)
    box: Box  # Rendered pixels, before any thumbnail reduction.
    space_before: str = " "
    weak: bool = False
    agreed: bool = field(default=False, compare=False)
    turn: int = 0  # Clockwise quarter turns on the rendered page.
    baseline: int | None = field(default=None, compare=False)

    @property
    def local_box(self) -> Box:
        """Coordinates along and across the writing direction, for grouping only."""
        x, y, r, b = self.box
        if self.turn == 1:
            return y, -r, b, -x
        if self.turn == 2:
            return -r, -b, -x, -y
        if self.turn == 3:
            return -b, x, -y, r
        return self.box

    @property
    def line(self) -> int:
        # A character origin stays on the baseline even for punctuation.
        # Docling exposes word rectangles, so use their lower edge.
        return self.baseline if self.baseline is not None else self.local_box[3]


def _bounds(words: list[Word]) -> Box:
    left, top, right, bottom = zip(*(word.box for word in words))
    return min(left), min(top), max(right), max(bottom)


def join_numeric_words(words: list[Word]) -> list[Word]:
    """Reunite a separator split from its digits by PDF text runs."""
    result = []
    separators = ".,٫，．"
    for word in words:
        if result and result[-1].turn == word.turn:
            previous = result[-1]
            a, b = previous.text, word.text
            # PDFium can insert a space before a decimal point, and a
            # tiny punctuation box can also trigger the column-gap rule.
            # Never delete spaces between bare numbers or across a gutter.
            leading = a[-1].isdecimal() and b[0] in separators and (len(b) == 1 or b[1].isdecimal())
            trailing = len(a) >= 2 and a[-2].isdecimal() and a[-1] in separators and b[0].isdecimal()
            if leading or trailing:
                _, y0, x1, y1 = previous.local_box
                left, top, _, bottom = word.local_box
                height = max(y1 - y0, bottom - top)
                overlap = min(y1, bottom) - max(y0, top)
                # A space after punctuation can also separate list items.
                gap = height * (0.30 if leading else 0.15)
                if (-2 <= left - x1 <= max(2, gap) and abs(previous.line - word.line) <= max(2, height * 0.35)
                        and overlap >= 0.65 * min(y1 - y0, bottom - top)
                        and len(a) + len(b) <= 100):
                    result[-1] = Word(a + b, _bounds([previous, word]), previous.space_before,
                                      previous.weak or word.weak, turn=word.turn, baseline=previous.baseline)
                    continue
        result.append(word)
    return result


@dataclass(frozen=True)
class Span:
    text: str = field(repr=False)
    box: Box  # Top-left origin, normalized to 0–1000 on each axis.
    uncertain: bool
    row: int
    agreed: bool = False
    left_relation: Literal["aligned", "values"] | None = None

    @property
    def centre(self) -> Point:
        left, top, right, bottom = self.box
        return (left + right) // 2, (top + bottom) // 2

    @property
    def extent(self) -> tuple[Point, Point]:
        # A crop around the midpoint alone can lose a sign or label at
        # either end of a line. Keep both ends with the surrounding text.
        left, top, right, bottom = self.box
        return (left, top), (right, bottom)


@dataclass(frozen=True)
class NativeConflict:
    box: Box  # Normalized, like Span.box.
    pdfium: str = field(repr=False)
    docling: str = field(repr=False)


@dataclass(frozen=True)
class Layout:
    spans: tuple[Span, ...]
    truncated: bool
    conflicts: tuple[NativeConflict, ...]
    # The full render is released before inference. Retain only its
    # downsampled edge mask and the word rectangles in mask coordinates.
    size: tuple[int, int]
    edges: bytes = field(repr=False)
    word_boxes: tuple[Box, ...] = field(repr=False)
    small_words: tuple[Point, ...]


@dataclass(frozen=True)
class VisualSignals:
    small: tuple[Point, ...]
    columns: tuple[Point, ...]
    dense: tuple[Point, ...]
    unexplained: tuple[Point, ...]
    possible_print: bool
    masked_photos: int


def _height(word: Word) -> int:
    _, top, _, bottom = word.local_box
    return bottom - top


def _rows(words: list[Word]):
    # Work in one orientation at a time. A loose punctuation box or a
    # superscript must not determine the tolerance for an entire line.
    row = []
    for word in sorted(words, key=lambda w: (w.line, -_height(w))):
        if row and word.line - row[0].line > max(2, 0.32 * _height(row[0])):
            yield sorted(row, key=lambda w: w.local_box[0])
            row = []
        row.append(word)
    if row:
        yield sorted(row, key=lambda w: w.local_box[0])


def _gutter(row: list[Word], start: int, end: int) -> bool:
    # A narrow gap is only interesting if the space persists at the same
    # location on neighbouring lines. Ignore indents and ragged line ends.
    i = bisect_right(row, (start + end) / 2, key=lambda w: w.local_box[0])
    return (0 < i < len(row) and row[i - 1].local_box[2] <= start
            and row[i].local_box[0] >= end)


def _groups(row: list[Word], nearby: list[list[Word]], height: float) -> list[list[Word]]:
    groups = []
    for word in row:
        if not groups:
            groups.append([word])
            continue
        previous = groups[-1][-1]
        start, end = previous.local_box[2], word.local_box[0]
        gap = end - start
        # Split wide spaces immediately. In dense prose a column gutter
        # may be little wider than a space, so inspect its middle half.
        separate = gap >= height or previous.weak != word.weak
        if not separate and gap >= 0.45 * height:
            inset = gap // 4
            separate = sum(_gutter(line, start + inset, end - inset) for line in nearby) >= 2
        if separate:
            groups.append([])
        groups[-1].append(word)
    return groups


def _aligned(a: list[Word], b: list[Word], tolerance: float) -> bool:
    # Cells can be left, right or centre aligned. A shared edge of the
    # gutter alone is insufficient: check each column independently.
    x, r = a[0].local_box[0], a[-1].local_box[2]
    u, w = b[0].local_box[0], b[-1].local_box[2]
    return min(abs(x - u), abs(r - w), abs(x + r - u - w) / 2) <= tolerance


def _value(group: list[Word]) -> bool:
    # Look for a compact quantity column, not a date buried in prose.
    if len(group) > 3:
        return False
    text = "".join(w.text for w in group)
    return any(c.isdecimal() for c in text) and sum(c.isalpha() for c in text) <= 4


def _left_relation(
    left: list[Word], right: list[Word], nearby: list[list[list[Word]]], height: float,
) -> Literal["aligned", "values"] | None:
    middle = (left[-1].local_box[2] + right[0].local_box[0]) / 2
    relation = None
    for groups in nearby:
        i = bisect_right(groups, middle, key=lambda group: group[0].local_box[0])
        if (0 < i < len(groups) and _aligned(left, groups[i - 1], height * 0.55)
                and _aligned(right, groups[i], height * 0.55)):
            relation = "aligned"
            if (_value(left) and _value(groups[i - 1])) or (_value(right) and _value(groups[i])):
                return "values"
    return relation


def _grouped_rows(words: list[Word]):
    """Return each line's groups together with those of nearby lines."""
    for _, oriented in groupby(sorted(words, key=lambda w: w.turn), key=lambda w: w.turn):
        rows = list(_rows(list(oriented)))
        heights = [median(_height(w) for w in row) for row in rows]
        # Restrict the search to local lines of comparable scale. Headers
        # and distant panels often share a page-wide alignment grid.
        neighbours = [
            [j for j in range(max(0, i - 3), min(len(rows), i + 4))
             if i != j and 0.6 * h <= heights[j] <= 1.7 * h
             and abs(rows[j][0].line - rows[i][0].line) <= 5 * h]
            for i, h in enumerate(heights)
        ]
        lines = [_groups(row, [rows[j] for j in neighbours[i]], heights[i]) for i, row in enumerate(rows)]
        for i, groups in enumerate(lines):
            yield groups, [lines[j] for j in neighbours[i]], heights[i]


def _spans(words: list[Word], image: Image.Image):
    width, height = image.size
    for index, (groups, nearby, line_height) in enumerate(_grouped_rows(words)):
        previous_uncertain = True
        for k, group in enumerate(groups):
            box = _bounds(group)
            # Multiple text layers and overlapping glyphs are weak evidence.
            # Coincident copies should never demand multiple transcriptions.
            overlap = any(b.local_box[0] < a.local_box[2] - 2 for a, b in zip(group, group[1:]))
            duplicate = len(set(group)) < len(group)
            order = {unicodedata.bidirectional(c) for w in group for c in w.text}
            rtl = bool(order.intersection(("R", "AL")))
            ordered = reversed(group) if rtl else group
            text = "".join(w.space_before + w.text for w in ordered).strip()
            with image.crop(box) as region:
                lo, hi = region.getextrema()
            uncertain = group[0].weak or duplicate or overlap or hi - lo < 8 or (rtl and "L" in order)
            # Inspection filters uncertain spans. Do not accidentally
            # associate cells on opposite sides of a filtered span.
            relation = None if previous_uncertain else _left_relation(groups[k - 1], group, nearby, line_height)
            previous_uncertain = uncertain
            x0, y0, x1, y1 = box
            normalized = (round(x0 * 1000 / width), round(y0 * 1000 / height),
                          round(x1 * 1000 / width), round(y1 * 1000 / height))
            yield Span(text, normalized, uncertain, index, all(w.agreed for w in group), relation)


def _edge_mask(gray: Image.Image, size: tuple[int, int]) -> bytes:
    # Use projections of rendered edges so the same signals work on scans.
    with gray.resize(size, Image.Resampling.BOX) as reduced, reduced.filter(ImageFilter.FIND_EDGES) as edges:
        width, height = size
        edges.paste(0, (0, 0, width, 1))
        edges.paste(0, (0, height - 1, width, height))
        edges.paste(0, (0, 0, 1, height))
        edges.paste(0, (width - 1, 0, width, height))
        with edges.point(lambda p: 255 if p >= 48 else 0) as mask:
            return mask.tobytes()


def _possible_print(image: Image.Image) -> bool:
    # A caption or sign on a quiet background can be part of the raster
    # itself. Look for an isolated line of separate, similarly tall marks.
    # Texture alone, even with many edges, is insufficient.
    _, rows = image.getprojection()
    for band in re.finditer(rb"[^\x00]+", bytes(rows)):
        height = band.end() - band.start()
        if height < 3 or image.width < 4 * height:
            continue
        with image.crop((0, band.start(), image.width, band.end())) as line:
            columns, _ = line.getprojection()
            marks = 0
            for run in re.finditer(rb"[^\x00]+", bytes(columns)):
                if run.end() - run.start() > 2 * height:
                    continue
                with line.crop((run.start(), 0, run.end(), height)) as mark:
                    bounds = mark.getbbox()
                if bounds and bounds[3] - bounds[1] >= height / 2:
                    marks += 1
                    if marks >= 5:
                        return True
    return False


def visual_signals(layout: Layout, photos: tuple[Box, ...]) -> VisualSignals:
    width, height = layout.size
    possible_print = False
    with Image.frombytes("L", layout.size, layout.edges) as mask:
        # A band can span a quarter of the page. Mask only the photo
        # pixels before projection so neighbouring detail still counts
        # even when the centre of its band or tile falls inside a photo.
        exclusions = []
        for left, top, right, bottom in photos:
            box = (round(left * width / 1000), round(top * height / 1000),
                   round(right * width / 1000), round(bottom * height / 1000))
            if box[0] >= box[2] or box[1] >= box[3]:
                continue
            with mask.crop(box) as region:
                if _possible_print(region):
                    possible_print = True
                    exclusions.clear()
                    break
            exclusions.append(box)
        for box in exclusions:
            mask.paste(0, box)
        # Repeated short bands separated by whitespace suggest small type.
        small, columns = [], []
        with mask.resize((4, height), Image.Resampling.BOX) as bands:
            data = bands.tobytes()
            for i in range(4):
                runs = re.finditer(rb"[\x04-\xff]+", data[i::4])
                ys = [m.start() for m in runs if 2 <= m.end() - m.start() <= 7]
                if len(ys) >= 6:
                    small.extend((125 + i * 250, round(y * 1000 / height)) for y in ys)
        # Seek a sustained internal gutter with content on both sides.
        with mask.resize((32, 8), Image.Resampling.BOX) as grid:
            data = grid.tobytes()
            for x in range(5, 27):
                ys = [y for y in range(8) if data[y * 32 + x] < 2
                      and min(data[y * 32 + x - 2], data[y * 32 + x + 2]) >= 6]
                if len(ys) >= 4:
                    columns.extend((round((x + 0.5) * 1000 / 32), 62 + y * 125) for y in ys)
        dense = _busy_tiles(mask)
        for box in layout.word_boxes:
            mask.paste(0, box)
        residual = _busy_tiles(mask)
        # A short raster caption outside the photo can fall below the
        # usual threshold for unexplained tiles once texture is gone.
        if exclusions and _possible_print(mask):
            possible_print = True
    # A busy patch in one corner does not imply a dense page.
    return VisualSignals(tuple(small) + layout.small_words, tuple(columns),
                         tuple(dense) if len(dense) >= 16 else (), tuple(residual), possible_print, len(exclusions))


def _busy_tiles(mask: Image.Image) -> list[Point]:
    with mask.resize((8, 8), Image.Resampling.BOX) as grid:
        return [(62 + (i % 8) * 125, 62 + (i // 8) * 125)
                for i, value in enumerate(grid.tobytes()) if value >= 24]


def page_layout(
    image: Image.Image, words: list[Word], truncated: bool, conflicts: tuple[NativeConflict, ...] = (),
) -> Layout:
    scale = min(1.0, 1200 / max(image.size))
    size = tuple(round(d * scale) for d in image.size)
    with image.convert("L") as gray:
        spans = tuple(_spans(words, gray))
        edges = _edge_mask(gray, size)
    boxes, small = [], []
    for word in words:
        left, top, right, bottom = word.box
        boxes.append((int(left * scale) - 1, int(top * scale) - 1,
                      int(right * scale) + 2, int(bottom * scale) + 2))
        if _height(word) < 17 and len(word.text) >= 2:
            small.append((round(500 * (left + right) / image.width), round(500 * (top + bottom) / image.height)))
    return Layout(spans, truncated, conflicts, size, edges, tuple(boxes), tuple(small))

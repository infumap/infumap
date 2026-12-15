# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Page-local evidence from the rendered pixels and optional PDF text layer."""

from __future__ import annotations

import re
import unicodedata
from dataclasses import dataclass, field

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


def join_numeric_words(words: list[Word]) -> list[Word]:
    """Reunite a separator split from its digits by PDF text runs."""
    result = []
    separators = ".,٫，．"
    for word in words:
        if result:
            previous = result[-1]
            a, b = previous.text, word.text
            # PDFium can insert a space before a decimal point, and a
            # tiny punctuation box can also trigger the column-gap rule.
            # Never delete spaces between bare numbers or across a gutter.
            leading = a[-1].isdecimal() and b[0] in separators and (len(b) == 1 or b[1].isdecimal())
            trailing = len(a) >= 2 and a[-2].isdecimal() and a[-1] in separators and b[0].isdecimal()
            if leading or trailing:
                x0, y0, x1, y1 = previous.box
                left, top, right, bottom = word.box
                height = max(y1 - y0, bottom - top)
                overlap = min(y1, bottom) - max(y0, top)
                # A space after punctuation can also separate list items.
                gap = height * (0.30 if leading else 0.15)
                if (-2 <= left - x1 <= max(2, gap) and overlap >= 0.65 * min(y1 - y0, bottom - top)
                        and len(a) + len(b) <= 100):
                    box = (x0, min(y0, top), max(x1, right), max(y1, bottom))
                    result[-1] = Word(a + b, box, previous.space_before, previous.weak or word.weak)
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
    small: tuple[Point, ...]
    columns: tuple[Point, ...]
    dense: tuple[Point, ...]
    unexplained: tuple[Point, ...]
    truncated: bool
    conflicts: tuple[NativeConflict, ...] = ()


def _rows(words: list[Word]):
    # Trust only short horizontal runs. PDF character order can interleave
    # columns or visit rows in reverse. Never join text across a wide gutter.
    row = []
    for word in sorted(words, key=lambda w: w.box[1] + w.box[3]):
        _, top, _, bottom = word.box
        centre = (top + bottom) / 2
        if row and centre - baseline > min(height, bottom - top) * 0.45:
            yield row
            row = []
        if not row:
            baseline = centre
            height = bottom - top
        row.append(word)
    if row:
        yield row


def _spans(words: list[Word], image: Image.Image):
    width, height = image.size
    for index, row in enumerate(_rows(words)):
        row.sort(key=lambda w: w.box[0])
        groups = []
        for word in row:
            left, top, right, bottom = word.box
            if (not groups or left - groups[-1][-1].box[2] > 3 * (bottom - top)
                    or word.weak != groups[-1][-1].weak):
                groups.append([])
            groups[-1].append(word)
        for group in groups:
            left, top, right, bottom = zip(*(w.box for w in group))
            box = min(left), min(top), max(right), max(bottom)
            # Multiple text layers and overlapping glyphs are weak evidence.
            # Coincident copies should never demand multiple transcriptions.
            overlap = any(x < previous - 2 for x, previous in zip(left[1:], right))
            duplicate = len(set(group)) < len(group)
            order = {unicodedata.bidirectional(c) for w in group for c in w.text}
            rtl = bool(order.intersection(("R", "AL")))
            if rtl:
                group.reverse()
            text = "".join(w.space_before + w.text for w in group).strip()
            with image.crop(box) as region:
                lo, hi = region.getextrema()
            uncertain = group[0].weak or duplicate or overlap or hi - lo < 8 or (rtl and "L" in order)
            x0, y0, x1, y1 = box
            normalized = (round(x0 * 1000 / width), round(y0 * 1000 / height),
                          round(x1 * 1000 / width), round(y1 * 1000 / height))
            yield Span(text, normalized, uncertain, index, all(w.agreed for w in group))


def _visual_layout(gray: Image.Image, words: list[Word]):
    # Use projections of rendered edges so the same signals work on scans.
    # Downsample once and retain only locations, never an extra model view.
    scale = min(1.0, 1200 / max(gray.size))
    size = tuple(round(d * scale) for d in gray.size)
    with gray.resize(size, Image.Resampling.BOX) as reduced, reduced.filter(ImageFilter.FIND_EDGES) as edges:
        width, height = size
        edges.paste(0, (0, 0, width, 1))
        edges.paste(0, (0, height - 1, width, height))
        edges.paste(0, (0, 0, 1, height))
        edges.paste(0, (width - 1, 0, width, height))
        mask = edges.point(lambda p: 255 if p >= 48 else 0)
    with mask:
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
        for word in words:
            x0, y0, x1, y1 = word.box
            mask.paste(0, (int(x0 * scale) - 1, int(y0 * scale) - 1,
                           int(x1 * scale) + 2, int(y1 * scale) + 2))
        residual = _busy_tiles(mask)
    # A busy patch in one corner does not imply a dense page.
    return small, columns, dense if len(dense) >= 16 else [], residual


def _busy_tiles(mask: Image.Image) -> list[Point]:
    with mask.resize((8, 8), Image.Resampling.BOX) as grid:
        return [(62 + (i % 8) * 125, 62 + (i // 8) * 125)
                for i, value in enumerate(grid.tobytes()) if value >= 24]


def page_layout(
    image: Image.Image, words: list[Word], truncated: bool, conflicts: tuple[NativeConflict, ...] = (),
) -> Layout:
    with image.convert("L") as gray:
        spans = tuple(_spans(words, gray))
        small, columns, dense, residual = _visual_layout(gray, words)
    for word in words:
        left, top, right, bottom = word.box
        if bottom - top < 17 and len(word.text) >= 2:
            small.append((round(500 * (left + right) / image.width), round(500 * (top + bottom) / image.height)))
    return Layout(spans, tuple(small), tuple(columns), tuple(dense), tuple(residual), truncated, conflicts)

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Optional PDFium text hints for a rendered page."""

from __future__ import annotations

import math
from collections.abc import Iterator
from contextlib import closing
from dataclasses import dataclass

import pypdfium2 as pdfium

# Leave room in the default 65,536-token context for the image, instructions
# and a 16,384-token reread even if every hint byte consumes a token.
MAX_TEXT_HINT_BYTES = 32 * 1024
# PDFium counts whitespace and characters outside the crop as well.
MAX_GEOMETRY_CHARS = 65_536
Box = tuple[float, float, float, float]
_Glyph = tuple[int, int, Box]  # PDFium index, bounded text offset, character box


@dataclass(frozen=True)
class TextHint:
    content: str = ""
    positioned: bool = False
    nonspace_chars: int = 0

    @property
    def format(self) -> str:
        if not self.content:
            return "none"
        return "positioned" if self.positioned else "plain"


@dataclass(frozen=True)
class _Line:
    box: Box
    value: str
    turn: int
    first_weight: int
    last_weight: int
    gap: str


def _union(a: Box, b: Box) -> Box:
    return min(a[0], b[0]), min(a[1], b[1]), max(a[2], b[2]), max(a[3], b[3])


def _adjacent(a: Box, b: Box, vertical: bool, whitespace: str) -> bool:
    # Compare adjacent glyphs across the baseline and along it. PDFium can
    # put separate column headings on one line with only a space between them.
    left, bottom, right, top = a
    x0, y0, x1, y1 = b
    if vertical:
        left, bottom, right, top = bottom, left, top, right
        x0, y0, x1, y1 = y0, x0, y1, x1
    overlap = min(top, y1) - max(bottom, y0)
    gap = max(x0 - right, left - x1)
    if "\n" in whitespace:
        # PDFium sometimes inserts a newline between touching glyphs in a
        # single value. A normal word gap is too wide to erase a newline.
        height = max(top - bottom, y1 - y0)
        return (whitespace == "\n" and height > 0 and overlap >= 0.9 * height
                and abs(gap) <= 0.05 * height)
    return overlap >= 0.5 * min(top - bottom, y1 - y0) and gap <= max(top - bottom, y1 - y0)


def _align(text: pdfium.PdfTextPage, content: str, page_box: Box) -> tuple[str, list[_Glyph]]:
    # Bounded text and character indices need not agree, even about newlines.
    # Retain the bounded text's spacing and only use matching glyph positions.
    left, bottom, right, top = page_box
    count = text.count_chars()
    positions = []
    pieces = []
    start = pos = 0
    for index in range(min(count, MAX_GEOMETRY_CHARS)):
        char = chr(pdfium.raw.FPDFText_GetUnicode(text, index))
        if char.isspace() or char == "\x00":
            continue
        # PDFium indexes off-page template text that get_text_bounded omits.
        # Skip it before matching, even if it happens to match the next letter.
        box = text.get_charbox(index, loose=True)
        if not all(map(math.isfinite, box)):
            raise ValueError("Invalid PDF text position.")
        x0, y0, x1, y1 = box
        if x1 <= left or x0 >= right or y1 <= bottom or y0 >= top:
            continue
        while pos < len(content) and content[pos].isspace():
            pos += 1
        if pos == len(content) or content[pos] != char:
            positions.clear()
            break
        # PDFium encodes some visible line-end hyphens as U+0002. Restore
        # only confirmed markers, including when geometry later fails.
        if char == "\x02" and pdfium.raw.FPDFText_IsHyphen(text, index) == 1:
            pieces.extend((content[start:pos], "-"))
            start = pos + 1
        positions.append((index, pos, box))
        pos += 1

    if pos != len(content) and count <= MAX_GEOMETRY_CHARS:
        positions.clear()
    if pieces:
        pieces.append(content[start:])
        content = "".join(pieces)
    return content, positions


def _read_lines(text: pdfium.PdfTextPage, content: str, positions: list[_Glyph]) -> Iterator[_Line]:
    def finish(gap: str) -> _Line:
        return _Line(
            bounds, content[start:end].replace("\n", ""), direction,
            pdfium.raw.FPDFText_GetFontWeight(text, first),
            pdfium.raw.FPDFText_GetFontWeight(text, last), gap,
        )

    previous = None
    end = 0
    emitted = False
    for index, pos, box in positions:
        turn = round(pdfium.raw.FPDFText_GetCharAngle(text, index) / (math.pi / 2)) % 4
        gap = content[end:pos]
        if (previous is None or turn != direction
                or not _adjacent(previous, box, bool(turn % 2), gap)):
            if previous is not None:
                yield finish(gap)
                emitted = True
            first, start, direction, bounds = index, pos, turn, box
        else:
            bounds = _union(bounds, box)
        previous, last, end = box, index, pos + 1

    # At the geometry limit prefer complete lines unless the first line alone
    # exhausts the budget. The byte cap below also handles that case.
    if previous is not None and (end == len(content) or not emitted):
        yield finish("")


def _continues(a: _Line, b: _Line) -> bool:
    # Compare consecutive lines in PDF space, before rounding or rotating.
    # Loose glyph heights include font padding, so lines can overlap. The
    # nominal font size can be identical across a whole transformed page.
    if a.turn != 0 or b.turn != 0:
        return False
    left, bottom, right, top = a.box
    x0, y0, x1, y1 = b.box
    height = top - bottom
    if height <= 0 or abs(y1 - y0 - height) > 0.12 * height:
        return False
    if not 0.55 * height <= bottom - y0 <= 1.25 * height:
        return False
    # Allow left-aligned and centred passages, including a short final line.
    centre_shift = abs((left + right) - (x0 + x1)) / 2
    if min(abs(left - x0), centre_shift) > 0.35 * height:
        return False
    if a.value.endswith("-"):
        # A PDFium hyphen joins the two fragments without a space in
        # bounded text. Do not guess how to join a literal spaced dash.
        return not a.gap and len(a.value) > 1 and a.value[-2].isalnum() and b.value[0].isalnum()
    # Alignment alone is also common in columns of labels and numbers.
    # Require prose and evidence of a wrap, keeping new items separate.
    if a.last_weight != b.first_weight or a.value.isupper() or len(a.value.split()) < 3:
        return False
    # A space before the line break can survive a word wrap, even where
    # the next line starts a new sentence in the same paragraph.
    return (a.gap == " \n" and b.value[0].isalpha()) or (a.gap == "\n" and b.value[0].islower())


def _positioned(lines: Iterator[_Line], page: pdfium.PdfPage, bitmap: pdfium.PdfBitmap) -> str:
    transform = bitmap.get_posconv(page)

    def prefix(box: Box) -> str:
        # Use the renderer's transform so page rotation and cropping match the image.
        left, bottom, right, top = box
        x0, y0 = transform.to_bitmap(left, bottom)
        x1, y1 = transform.to_bitmap(right, top)
        x0, x1 = sorted((x0, x1))
        y0, y1 = sorted((y0, y1))
        x0, x1 = max(0, x0), min(bitmap.width, x1)
        y0, y1 = max(0, y0), min(bitmap.height, y1)
        if x0 >= x1 or y0 >= y1:
            raise ValueError("Text outside rendered page.")
        bounds = (round(1000 * x0 / bitmap.width), round(1000 * y0 / bitmap.height),
                  round(1000 * x1 / bitmap.width), round(1000 * y1 / bitmap.height))
        return f"[{','.join(map(str, bounds))}] "

    # Budget one source line at a time so a long paragraph crossing the
    # byte limit doesn't discard all of its earlier, complete lines.
    previous = next(lines, None)
    if previous is None:
        return ""
    box = previous.box
    header = 0
    parts = [prefix(box), previous.value]
    remaining = MAX_TEXT_HINT_BYTES - len(parts[header]) - len(previous.value.encode("utf-8"))
    for line in lines:
        remaining -= len(line.value.encode("utf-8"))
        if _continues(previous, line):
            box = _union(box, line.box)
            separator = "" if previous.value.endswith("-") else " "
            label = prefix(box)
            remaining -= len(label) - len(parts[header]) + len(separator)
            if remaining < 0:
                break
            parts[header] = label
            parts.append(separator)
        else:
            box = line.box
            label = prefix(box)
            remaining -= 1 + len(label)
            if remaining < 0:
                break
            parts.append("\n")
            header = len(parts)
            parts.append(label)
        parts.append(line.value)
        previous = line
    return "".join(parts)


def page_text_hint(page: pdfium.PdfPage, bitmap: pdfium.PdfBitmap) -> TextHint:
    content = ""
    positioned = ""
    try:
        with closing(page.get_textpage()) as text:
            page_box = page.get_bbox()
            raw_text = text.get_text_bounded(*page_box, errors="replace")
            content = raw_text.replace("\r\n", "\n").replace("\x00", " ").strip()
            if content:
                content, positions = _align(text, content, page_box)
                if positions:
                    positioned = _positioned(_read_lines(text, content, positions), page, bitmap)
    except (pdfium.PdfiumError, ValueError, OverflowError):
        # Geometry is optional. Keep plain text if it was available.
        pass

    return TextHint(
        _limit_hint(positioned or content),
        positioned=bool(positioned),
        nonspace_chars=sum(not char.isspace() for char in content),
    )


def _limit_hint(content: str) -> str:
    encoded = content[:MAX_TEXT_HINT_BYTES + 1].encode("utf-8")
    if len(encoded) <= MAX_TEXT_HINT_BYTES:
        return content
    # Drop the last partial line, including any incomplete coordinate prefix.
    prefix = encoded[:MAX_TEXT_HINT_BYTES].decode("utf-8", errors="ignore")
    return prefix.rpartition("\n")[0] or prefix

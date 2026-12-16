# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Optional PDFium text hints for a rendered page."""

from __future__ import annotations

import math
from contextlib import closing
from dataclasses import dataclass

import pypdfium2 as pdfium

# Leave room in the default 65,536-token context for the image, instructions
# and a 16,384-token reread even if every hint byte consumes a token.
MAX_TEXT_HINT_BYTES = 32 * 1024
# PDFium counts whitespace and characters outside the crop as well.
MAX_GEOMETRY_CHARS = 65_536
Box = tuple[float, float, float, float]


@dataclass(frozen=True)
class TextHint:
    content: str = ""
    positioned: bool = False

    @property
    def format(self) -> str:
        if not self.content:
            return "none"
        return "positioned" if self.positioned else "plain"


def _adjacent(a: Box, b: Box, vertical: bool) -> bool:
    # Compare adjacent glyphs across the baseline and along it. PDFium can
    # put separate column headings on one line with only a space between them.
    left, bottom, right, top = a
    x0, y0, x1, y1 = b
    if vertical:
        left, bottom, right, top = bottom, left, top, right
        x0, y0, x1, y1 = y0, x0, y1, x1
    overlap = min(top, y1) - max(bottom, y0)
    gap = max(x0 - right, left - x1)
    return overlap >= 0.5 * min(top - bottom, y1 - y0) and gap <= max(top - bottom, y1 - y0)


def _positioned(text: pdfium.PdfTextPage, content: str, bitmap: pdfium.PdfBitmap) -> str:
    count = text.count_chars()
    transform = bitmap.get_posconv(text.page)
    lines = []
    start = pos = 0
    previous = None
    direction = None

    def finish() -> None:
        # Use the renderer's transform so page rotation and cropping match the image.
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
        lines.append(f"[{','.join(map(str, bounds))}] {content[start:pos].rstrip()}")

    for index in range(min(count, MAX_GEOMETRY_CHARS)):
        char = chr(pdfium.raw.FPDFText_GetUnicode(text, index))
        if char.isspace() or char == "\x00":
            continue
        # Character indices and the bounded text string can differ. Only add
        # coordinates if we can keep the existing hint's text and word spacing.
        gap_start = pos
        while pos < len(content) and content[pos].isspace():
            pos += 1
        if pos == len(content) or content[pos] != char:
            return ""
        box = text.get_charbox(index, loose=True)
        if not all(map(math.isfinite, box)):
            return ""
        turn = round(pdfium.raw.FPDFText_GetCharAngle(text, index) / (math.pi / 2)) % 4
        x0, y0, x1, y1 = box
        if (previous is None or turn != direction or "\n" in content[gap_start:pos]
                or not _adjacent(previous, box, bool(turn % 2))):
            if previous is not None:
                finish()
            start = pos
            left, bottom, right, top = box
        else:
            left, bottom = min(left, x0), min(bottom, y0)
            right, top = max(right, x1), max(top, y1)
        previous, direction = box, turn
        pos += 1

    if previous is None or (pos != len(content) and count <= MAX_GEOMETRY_CHARS):
        return ""
    # At the geometry limit prefer complete lines unless the first line alone
    # exhausts the budget. The byte cap below also handles that case.
    if pos == len(content) or not lines:
        finish()
    return "\n".join(lines)


def page_text_hint(page: pdfium.PdfPage, bitmap: pdfium.PdfBitmap) -> TextHint:
    content = ""
    lines = ""
    try:
        with closing(page.get_textpage()) as text:
            content = text.get_text_bounded(errors="replace").replace("\r\n", "\n").replace("\x00", " ").strip()
            if content:
                lines = _positioned(text, content, bitmap)
    except (pdfium.PdfiumError, ValueError, OverflowError):
        # Geometry is optional. Keep plain text if it was available.
        pass

    if lines:
        return TextHint(_limit_hint(lines), positioned=True)
    return TextHint(_limit_hint(content))


def _limit_hint(content: str) -> str:
    encoded = content[:MAX_TEXT_HINT_BYTES + 1].encode("utf-8")
    if len(encoded) <= MAX_TEXT_HINT_BYTES:
        return content
    # Drop the last partial line, including any incomplete coordinate prefix.
    prefix = encoded[:MAX_TEXT_HINT_BYTES].decode("utf-8", errors="ignore")
    return prefix.rpartition("\n")[0] or prefix

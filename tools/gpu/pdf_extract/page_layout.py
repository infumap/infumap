# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Word geometry for matching positioned PDFium and Docling hints."""

from __future__ import annotations

from dataclasses import dataclass, field

Box = tuple[int, int, int, int]


@dataclass(frozen=True)
class Word:
    text: str = field(repr=False)
    box: Box  # Rendered pixels, before any thumbnail reduction.
    space_before: str = " "
    weak: bool = False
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

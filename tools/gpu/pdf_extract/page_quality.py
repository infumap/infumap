# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Validate the Markdown a reader will actually receive."""

from __future__ import annotations

import json
import re
import unicodedata
from dataclasses import dataclass
from typing import Any

from markdown_it import MarkdownIt
from markdown_it.token import Token

from page_layout import Box


class IncompletePage(ValueError):
    """A fresh reading may recover this page."""

    def __init__(self, message: str, code: str = "invalid_reading"):
        super().__init__(message)
        # Only static identifiers go to the normal GPU tools log.
        self.code = code


# Keep pipe tables as text. A table renderer can discard cells beyond the
# header width, and we need every value and the boundaries between them.
_MARKDOWN = MarkdownIt("commonmark", {"html": False})


def _inline_text(tokens: list[Token]) -> str:
    parts = []
    for token in tokens:
        if token.type in ("text", "text_special", "code_inline"):
            parts.append(token.content)
        elif token.type in ("softbreak", "hardbreak"):
            parts.append("\n")
        elif token.type == "image":
            parts.append(_inline_text(token.children or []))
    return "".join(parts)


def comparison_text(markdown: str, *, inline: bool = False) -> str:
    """Visible text for coverage checks. Keep exact Markdown for quotes and edits."""
    # Block parsing distinguishes a list marker in "- 25" from a sign in
    # "-25". A cell or edit fragment has no such block context.
    tokens = _MARKDOWN.parseInline(markdown) if inline else _MARKDOWN.parse(markdown)
    lines = []
    for token in tokens:
        if token.type == "inline":
            lines.append(_inline_text(token.children or []))
        elif token.type in ("fence", "code_block"):
            lines.append(token.content.rstrip("\n"))
    return "\n".join(lines)


MARKER = re.compile(r"\{\+?[0-9]+\}\s*-{8,}")
# Retain printed punctuation. A separator does not tell us the locale.
# Include non-breaking grouping spaces, but never join adjacent table cells.
_PRINTED = re.compile(
    r"(?:[+−﹣－＋-][^\S\r\n]*)?(?:\d+|[.,٫，．]\d+)(?:[.,'’٫٬，．\u00a0\u2009\u202f]\d+)*"
    r"(?:[^\S\r\n]*[%％٪‰‱])?"
)
# Treat an ASCII dash between numeric endpoints like an en dash when
# attached on the left or spaced on both sides. In "5 -25", the second
# value still has a sign. Never look across a cell divider or a line break.
_RANGE_DASH = re.compile(r"(?<=[\d%％٪‰‱])(?:-[ \t]*|[ \t]+-[ \t]+)(?=\d|[.,٫，．]\d)")


def printed_numbers(text: str) -> list[str]:
    return _PRINTED.findall(_RANGE_DASH.sub("–", text))


def number_key(printed: str) -> str:
    # Only fold typographic variants. Keep decimal position, precision,
    # sign and percent marks even when all digits are identical.
    key = "".join(
        str(unicodedata.decimal(c)) if c.isdecimal() else c
        for c in unicodedata.normalize("NFKC", printed).replace("−", "-").replace("٪", "%")
    )
    return re.sub(r"(?<!\d)\s+|\s+(?!\d)", "", key)


def number_shape(key: str) -> str:
    """Group plausible formatting variants without accepting them as equal."""
    # A final group of three might be a grouping or a decimal. Other
    # positions still distinguish e.g. 1.23 from 12.3.
    key = re.sub(r"(?<=\d)[^\d](?=\d{3}(?:\D|$))", "", key)
    return re.sub(r"(?<=\d)[^\d](?=\d)", ".", key)


def span_key(text: str) -> str:
    """Compare nearby text across word breaks, wrapping and Markdown markup."""
    # Preserve numeric boundaries and decimal position beside the labels.
    # This also distinguishes a row containing two cells from one long value.
    text = _RANGE_DASH.sub("–", unicodedata.normalize("NFC", text))

    def label(s: str) -> str:
        return "".join(c for c in s if c.isalnum() or unicodedata.category(c).startswith("M")
                       or unicodedata.category(c) == "Sc" or c in "%‰‱°/")

    parts = []
    start = 0
    for match in _PRINTED.finditer(text):
        before = text[start:match.start()].rstrip()
        parts.append(label(before))
        if start and before.lstrip() in ("–", "—"):
            # Two adjacent cells must not count as a transcription of a
            # printed range just because both endpoint values are present.
            parts.append("–")
        if before and unicodedata.category(before[-1]) == "Sc" and before[:-1].rstrip().endswith(("+", "-", "−")):
            parts.append(before[:-1].rstrip()[-1].replace("−", "-"))
        parts.append(f"[{number_shape(number_key(match[0]))}]")
        start = match.end()
    return "".join(parts) + label(text[start:])


def valid_body(body: str, *, empty: bool) -> bool:
    body = body.strip()
    if empty:
        return not body
    return (
        bool(body) and body.upper() not in ("[UNREADABLE]", "[DECORATIVE]", "[BLANK]", "[UNCLEAR]")
        and not any(MARKER.fullmatch(line.strip()) for line in body.splitlines())
    )


def region_box(value: Any) -> Box | None:
    if not isinstance(value, list) or len(value) != 4 or any(type(v) is not int for v in value):
        return None
    left, top, right, bottom = value
    if 0 <= left < right <= 1000 and 0 <= top < bottom <= 1000:
        return left, top, right, bottom
    return None


def page_location(box: Box) -> str:
    left, top, right, bottom = box
    return f"near {round((left + right) / 20)}% across and {round((top + bottom) / 20)}% down the page"


@dataclass(frozen=True)
class Region:
    description: str
    box: Box | None
    complex: bool = False

    @property
    def label(self) -> str:
        if self.description or not self.box:
            return self.description
        return f"Check the area {page_location(self.box)}."

    @property
    def warning(self) -> str:
        if not self.description or not self.box:
            return self.label
        return f"{self.description.rstrip('.')} ({page_location(self.box)})."

    @staticmethod
    def parse_many(value: Any) -> tuple[Region, ...]:
        entries = value if isinstance(value, list) else [value]
        result = []
        for entry in entries:
            if isinstance(entry, str):
                entry = {"description": entry}
            if not isinstance(entry, dict):
                continue
            text = entry.get("description") or entry.get("message")
            text = text.strip() if isinstance(text, str) else ""
            box = region_box(entry.get("box"))
            if text or box:
                result.append(Region(text, box, entry.get("complex") is True))
        return tuple(result)


def warning_regions(value: Any, inherited: tuple[Region, ...] = ()) -> tuple[Region, ...]:
    # Only the warnings field declares unresolved uncertainty. Verification
    # details and figure descriptions belong to separate fields, regardless
    # of how the model phrases them.
    # Prefer a located warning over an identical unlocated one, but keep
    # the same problem at two different positions separately addressable.
    grouped = {}
    for region in (*Region.parse_many(value), *inherited):
        key = " ".join(region.description.split()).rstrip(".").casefold()
        locations = grouped.setdefault(key, {})
        if region.box:
            locations.pop(None, None)
        if region.box or not locations:
            locations.setdefault(region.box, region)
    return tuple(region for locations in grouped.values() for region in locations.values())


@dataclass(frozen=True)
class Reading:
    markdown: str
    decorative: bool
    warnings: tuple[Region, ...]
    areas: tuple[Region, ...] = ()
    incomplete: bool = False
    figures: tuple[Region, ...] = ()
    decorative_photos: tuple[Box, ...] = ()
    scan: bool = False

    @property
    def regions(self) -> list[str]:
        return [area.label for area in self.areas]

    @classmethod
    def parse(cls, data: dict, *, allow_partial: bool = False) -> Reading:
        partial = allow_partial and data.get("status") == "incomplete"
        if not partial and data.get("status") not in ("complete", "decorative"):
            raise IncompletePage("Missing content or unreadable page.")
        decorative = data["status"] == "decorative"
        body = data.get("markdown")
        if not isinstance(body, str) or not valid_body(body, empty=decorative):
            raise IncompletePage("Missing or invalid page body, or extra page separator.")
        warnings = warning_regions(data.get("warnings"))
        areas = Region.parse_many(data.get("regions"))
        figures = Region.parse_many(data.get("figures"))
        # A photo can explain texture only within an explicitly located
        # rectangle. A page-level decorative decision still has to survive
        # the full false-blank checks.
        photos = data.get("decorative_photos")
        boxes = ()
        scan = data.get("scan") is True
        if not (decorative or partial) and data.get("scan") is False and isinstance(photos, list):
            boxes = tuple(dict.fromkeys(box for entry in photos if (box := region_box(entry))))
            # Do at most one page's worth of extra pixel inspection.
            # Overlapping proposals can otherwise rescan the same image
            # arbitrarily many times.
            if sum((r - x) * (b - y) for x, y, r, b in boxes) > 1000 * 1000:
                boxes = ()
        if decorative and (warnings or areas or figures):
            raise IncompletePage("Unresolved content on a page marked decorative.")
        if partial and not (areas or warnings):
            raise IncompletePage("Incomplete reading without a repair location.")
        return cls(body.strip(), decorative, warnings, areas, partial, figures, boxes, scan)


def parse_reply(content: str) -> dict:
    try:
        data = json.loads(content)
    except ValueError as exc:
        raise IncompletePage("Malformed page reading.", "malformed_json") from exc
    if not isinstance(data, dict):
        raise IncompletePage("Expected a JSON object in the page reading.")
    return data

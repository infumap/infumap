# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Validate the Markdown a reader will actually receive."""

from __future__ import annotations

import json
import re
import unicodedata
from dataclasses import dataclass
from typing import Any


class IncompletePage(ValueError):
    """A fresh reading may recover this page."""


MARKER = re.compile(r"\{\+?[0-9]+\}\s*-{8,}")
# Version 4 uses digits alone for its independent inventory. Keep this
# separate from coverage inspection until the reading policy changes.
NUMBER = re.compile(r"\d+(?:[.,'  ]\d+)*")


def numbers(text: str) -> list[str]:
    return [re.sub(r"\D", "", match) for match in NUMBER.findall(text)]


def is_amount(text: str) -> bool:
    """A quantity rather than an index: a fraction, grouping, percent or currency."""
    return bool(re.search(r"\d[.,]\d|\d\s*%|%\s*\d", text)) or any(
        unicodedata.category(c) == "Sc" for c in text
    )


# Retain printed punctuation. A separator does not tell us the locale.
# Include non-breaking grouping spaces, but never join adjacent table cells.
_PRINTED = re.compile(
    r"(?:[+−﹣－＋-][^\S\r\n]*)?(?:\d+|[.,٫，．]\d+)(?:[.,'’٫٬，．\u00a0\u2009\u202f]\d+)*"
    r"(?:[^\S\r\n]*[%％٪‰‱])?"
)


def printed_numbers(text: str) -> list[str]:
    return _PRINTED.findall(text)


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
    text = unicodedata.normalize("NFC", text)

    def label(s: str) -> str:
        return "".join(c for c in s if c.isalnum() or unicodedata.category(c).startswith("M")
                       or unicodedata.category(c) == "Sc" or c in "%‰‱°/")

    parts = []
    start = 0
    for match in _PRINTED.finditer(text):
        before = text[start:match.start()].rstrip()
        parts.append(label(before))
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


def descriptions(value: Any) -> list[str]:
    # A single description is as useful as a one-element list. Optional
    # review hints must not invalidate an otherwise complete transcription.
    if isinstance(value, str):
        value = [value]
    if not isinstance(value, list):
        return []
    return list(dict.fromkeys(s.strip() for s in value if isinstance(s, str) and s.strip()))


@dataclass(frozen=True)
class Reading:
    markdown: str
    decorative: bool
    warnings: list[str]
    regions: list[str]
    incomplete: bool = False

    @classmethod
    def parse(cls, data: dict, *, allow_partial: bool = False) -> Reading:
        partial = allow_partial and data.get("status") == "incomplete"
        if not partial and data.get("status") not in ("complete", "decorative"):
            raise IncompletePage("Missing content or unreadable page.")
        decorative = data["status"] == "decorative"
        body = data.get("markdown")
        if not isinstance(body, str) or not valid_body(body, empty=decorative):
            raise IncompletePage("Missing or invalid page body, or extra page separator.")
        warnings = descriptions(data.get("warnings"))
        regions = descriptions(data.get("regions"))
        if decorative and (warnings or regions):
            raise IncompletePage("Unresolved content on a page marked decorative.")
        if not warnings and not regions and "[unclear]" in body.casefold():
            warnings.append("Check the passage marked [unclear] against the original page.")
        if partial and not (regions or warnings):
            raise IncompletePage("Incomplete reading without a repair location.")
        return cls(body.strip(), decorative, warnings, regions, partial)


def parse_reply(content: str) -> dict:
    try:
        data = json.loads(content)
    except ValueError as exc:
        raise IncompletePage("Malformed page reading.") from exc
    if not isinstance(data, dict):
        raise IncompletePage("Expected a JSON object in the page reading.")
    return data

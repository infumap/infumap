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
# A number with any grouping or decimal separators. Comparing only its digits
# matches 1,234.5 with 1.234,5 and ignores units, scales and currency marks,
# which vary by language and document and cannot be listed in full.
NUMBER = re.compile(r"\d+(?:[.,'  ]\d+)*")


def numbers(text: str) -> list[str]:
    return [re.sub(r"\D", "", match) for match in NUMBER.findall(text)]


def is_amount(text: str) -> bool:
    """A quantity rather than an index: a fraction, grouping, percent or currency."""
    return bool(re.search(r"\d[.,]\d|\d\s*%|%\s*\d", text)) or any(
        unicodedata.category(c) == "Sc" for c in text
    )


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

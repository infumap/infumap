# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Structural checks for the model's page reading."""

from __future__ import annotations

import json
from dataclasses import dataclass

from page_markdown import MARKER


class IncompletePage(ValueError):
    """A fresh reading may recover this page."""

    def __init__(self, message: str, code: str = "invalid_reading"):
        super().__init__(message)
        # Only static identifiers go to the normal GPU tools log.
        self.code = code


def valid_body(body: str, *, empty: bool) -> bool:
    body = body.strip()
    if empty:
        return not body
    return (
        bool(body) and body.upper() not in ("[UNREADABLE]", "[DECORATIVE]", "[BLANK]", "[UNCLEAR]")
        and not any(MARKER.fullmatch(line.strip()) for line in body.splitlines())
    )


@dataclass(frozen=True)
class Reading:
    markdown: str
    decorative: bool
    warnings: list[str]

    @classmethod
    def parse(cls, data: dict, *, nonspace_chars: int) -> Reading:
        status = data.get("status")
        if status == "incomplete":
            raise IncompletePage("The model reported missing or unreadable content.", "incomplete")
        if status not in ("complete", "decorative"):
            raise IncompletePage("Missing or invalid page status.", "invalid_status")
        decorative = status == "decorative"
        body = data.get("markdown")
        if not isinstance(body, str) or not valid_body(body, empty=decorative):
            raise IncompletePage("Missing or invalid page body, or extra page separator.", "invalid_markdown")
        warnings = data.get("warnings", [])
        if not isinstance(warnings, list) or any(not isinstance(w, str) or not w.strip() for w in warnings):
            raise IncompletePage("Invalid page warnings.", "invalid_warnings")
        if decorative and warnings:
            raise IncompletePage("Unresolved content on a page marked decorative.", "invalid_status")
        # The model once marked an entire financial table decorative, then
        # transcribed it correctly on a fresh reading. Allow short template
        # text, but retry before silently dropping a page with substantial text.
        if decorative and nonspace_chars > 200:
            raise IncompletePage(
                "Page marked decorative despite substantial embedded text.", "decorative_with_text"
            )
        # Keep the uncertainty visible in Infumap even if the model marked
        # the passage inline and forgot to include a separate warning.
        if "[unclear]" in body.casefold() and not warnings:
            warnings = ["Check the passage marked [unclear] against the original PDF."]
        # Leading spaces on the first line can be Markdown code indentation.
        return cls("" if decorative else body.strip("\r\n"), decorative, [w.strip() for w in warnings])


def parse_reply(content: str) -> dict:
    try:
        data = json.loads(content)
    except ValueError as exc:
        raise IncompletePage("Malformed page reading.", "malformed_json") from exc
    if not isinstance(data, dict):
        raise IncompletePage("Expected a JSON object in the page reading.")
    return data

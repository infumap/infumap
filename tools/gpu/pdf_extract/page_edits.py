# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Resolve local review edits against one immutable draft."""

from __future__ import annotations

import re
from dataclasses import dataclass, field

from page_quality import IncompletePage


def optional_description(text: str) -> bool:
    # The reviewer must explicitly classify an addition as optional.
    # Even then, do not discard quantities, assignments or uncertainty.
    return bool(text.strip()) and not re.search(
        r"\d|\[unclear\]|[|%<>=←-⇿▲▼]|(?:->)|\b(?:arrows?|connects?|links?|feeds?|branches?|merges?|"
        r"flows?|paths?|series|legends?|axes|axis|scales?|rows?|columns?|represents?|corresponds?|"
        r"increases?|decreases?|greater|less|higher|lower|missing|uncertain|unreadable)\b",
        text, re.I,
    )


@dataclass
class Edit:
    index: int
    before: str = field(repr=False)
    after: str = field(repr=False)
    optional: bool
    start: int
    skipped: str = ""
    related: set[int] = field(default_factory=set)
    open_issues: list[int] = field(default_factory=list)

    @property
    def end(self) -> int:
        return self.start + len(self.before)

    def touches(self, text: str) -> bool:
        return bool(text) and any(part and (text in part or part in text) for part in (self.before, self.after))

    def insertion(self) -> str:
        # Allow an annotation inside a longer exact anchor, but never
        # classify a deletion or replacement of the original as optional.
        extra = len(self.after) - len(self.before)
        if extra <= 0:
            return ""
        start = next((i for i, c in enumerate(self.before) if c != self.after[i]), len(self.before))
        if self.before[start:] != self.after[start + extra:]:
            return ""
        return self.after[start:start + extra].strip()


@dataclass
class Recovery:
    edits: list[Edit] = field(default_factory=list)
    omitted: list[dict] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    blocked: list[int] = field(default_factory=list)

    @property
    def skipped(self) -> list[Edit]:
        return [edit for edit in self.edits if edit.skipped]

    def classify_skipped(self) -> None:
        for edit in self.skipped:
            addition = edit.insertion()
            if edit.before == edit.after:
                continue
            if addition.casefold() == "[unclear]":
                self.warnings.append(f"Check the unclear detail near {edit.before[:96]!r} in the PDF.")
            elif not (edit.optional and optional_description(addition)):
                self.blocked.append(edit.index)

    def assemble(self, draft: str) -> str:
        pending = self.skipped
        while pending:
            for index in pending.pop().related:
                linked = self.edits[index - 1]
                if not linked.skipped:
                    linked.skipped = "dependent_edit"
                    pending.append(linked)

        parts = []
        cursor = 0
        for edit in sorted((e for e in self.edits if not e.skipped), key=lambda e: e.start):
            parts.extend((draft[cursor:edit.start], edit.after))
            cursor = edit.end
        parts.append(draft[cursor:])
        return "".join(parts).strip()

    def report(self) -> dict:
        return {
            "edits": [
                {"index": e.index, "status": e.skipped or "applied", "related": sorted(e.related),
                 "open_issues": e.open_issues, "before": e.before[:160], "after": e.after[:160]}
                for e in self.edits
            ],
            "blocked": self.blocked, "omitted": self.omitted, "warnings": self.warnings,
        }


def _intersects(draft: str, ambiguous: Edit, other: Edit) -> bool:
    # Search only the window in which a repeated occurrence could
    # intersect the unique edit, including overlapping occurrences.
    return draft.find(ambiguous.before, max(0, other.start - len(ambiguous.before) + 1),
                      other.end + len(ambiguous.before) - 1) >= 0


def apply_edits(draft: str, items: object, recovery: Recovery, limit: int) -> str:
    if not isinstance(items, list) or not items or len(items) > limit:
        raise IncompletePage("Review returned an invalid edit list.", "invalid_edits")
    edits = recovery.edits
    for index, item in enumerate(items, 1):
        if not isinstance(item, dict):
            raise IncompletePage("Review returned an invalid local edit.", "invalid_edits")
        before, after = item.get("before"), item.get("after")
        dependencies = item.get("depends_on", [])
        if (not isinstance(before, str) or not before.strip() or not isinstance(after, str)
                or not isinstance(dependencies, list) or len(dependencies) > limit
                or any(type(n) is not int or not 1 <= n <= len(items) or n == index for n in dependencies)):
            raise IncompletePage("Review returned an invalid local edit.", "invalid_edits")
        start = draft.find(before)
        edit = Edit(index, before, after, item.get("optional") is True, start, related=set(dependencies))
        if start < 0:
            edit.skipped = "missing_anchor"
        elif draft.find(before, start + 1) >= 0:
            edit.skipped = "repeated_anchor"
        edits.append(edit)

    # Build the whole conflict graph before applying anything. Otherwise
    # the first item in an overlapping chain wins by list order.
    for edit in edits:
        for other in edits:
            if edit is other:
                continue
            if edit.start < 0 and edit.before in other.after:
                # A sequential edit targets the product of a previous edit.
                # Neither half of that change is safe to apply by itself.
                edit.related.add(other.index)
            elif edit.skipped == "repeated_anchor" and other.start >= 0 and _intersects(draft, edit, other):
                edit.related.add(other.index)
            elif (other.skipped != "repeated_anchor" and edit.start >= 0 and other.start >= 0
                  and edit.start < other.end and other.start < edit.end):
                edit.skipped = edit.skipped or "overlap"
                edit.related.add(other.index)
            if other.index in edit.related:
                other.related.add(edit.index)

    return recovery.assemble(draft)

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Compare independent page readings. Calculations never become source text."""

from __future__ import annotations

import json
import re
from collections import Counter, defaultdict
from dataclasses import dataclass
from decimal import Decimal
from itertools import groupby
from typing import Any


class IncompletePage(ValueError):
    """A fresh reading may recover this page."""


# Keep precision for rounding bounds, but compare equivalent printed magnitudes
# (including comma grouping and Unicode signs) by numeric value.
NUMBER = re.compile(r"\d+(?:,\d{3})*(?:\.\d+)?")
MARKER = re.compile(r"\{\+?[0-9]+\}\s*-{8,}")
SIGNS = str.maketrans({"−": "-", ",": ""})


def normalized(text: str) -> str:
    return "".join(c for c in text.casefold() if c.isalnum())


def amount(text: str) -> Decimal:
    return Decimal(text.translate(SIGNS))


def numbers(text: str) -> Counter[Decimal]:
    return Counter(amount(match.group()) for match in NUMBER.finditer(text))


def strings(value: Any) -> list[str]:
    if not isinstance(value, list) or not all(isinstance(x, str) and x.strip() for x in value):
        raise IncompletePage("Invalid list in page reading.")
    return [x.strip() for x in value]


@dataclass(frozen=True)
class Figure:
    metric: str
    category: str
    series: str
    period: str
    unit: str
    printed: str
    x: int
    y: int

    @property
    def key(self) -> tuple[str, ...]:
        labels = (self.metric, self.category, self.series, self.period, self.unit)
        return tuple(normalized(v.replace("%", " percent ").replace("$", " dollar ")) for v in labels)

    @property
    def value(self) -> Decimal:
        return amount(self.printed)

    @property
    def tolerance(self) -> Decimal:
        return Decimal("0.5").scaleb(self.value.as_tuple().exponent)


@dataclass
class Reading:
    raw: dict[str, Any]
    markdown: str
    panels: list[str]
    notes: list[str]
    figures: dict[str, Figure]
    warnings: list[str]
    decorative: bool

    @classmethod
    def parse(cls, content: str, *, blind: bool = False) -> Reading:
        try:
            data = json.loads(content)
            if data["status"] not in ("complete", "decorative"):
                raise IncompletePage("Uncovered panel, missing content or unreadable page.")
            decorative = data["status"] == "decorative"
            panels, notes = strings(data["panels"]), strings(data["notes"])
            warnings = strings(data["warnings"])
            markdown = "" if blind else data["markdown"]
            if not isinstance(markdown, str) or any(MARKER.fullmatch(s.strip()) for s in markdown.splitlines()):
                raise IncompletePage("Invalid page body or extra page separator.")
            if not blind and (bool(markdown.strip()) == decorative or markdown.strip() in ("[UNREADABLE]", "[DECORATIVE]")):
                raise IncompletePage("Missing or unreadable page body.")
            figures = {}
            if not isinstance(data["figures"], list):
                raise IncompletePage("Missing figure list.")
            for row in data["figures"]:
                ident, metric, category, series, period, unit, value, x, y = row
                if not all(isinstance(s, str) for s in row[:7]) or not metric.strip():
                    raise IncompletePage("Invalid figure labels.")
                if not ident.strip() or ident in figures or not re.fullmatch(r"[+−-]?\d{1,16}(?:,\d{3})*(?:\.\d{1,10})?", value):
                    raise IncompletePage("Invalid or duplicate figure identifier or value.")
                if not all(type(c) is int and 0 <= c <= 1000 for c in (x, y)):
                    raise IncompletePage("Missing figure location.")
                figures[ident] = Figure(metric, category, series, period, unit, value, x, y)
            if decorative and (panels or notes or figures):
                raise IncompletePage("Page with substantive content marked decorative.")
            if not isinstance(data["checks"], list):
                raise IncompletePage("Missing reconciliation checks.")
            return cls(data, markdown.strip(), panels, notes, figures, warnings, decorative)
        except IncompletePage:
            raise
        except (KeyError, TypeError, ValueError) as exc:
            raise IncompletePage("Malformed structured page reading.") from exc


def compare_figures(first: Reading, second: Reading) -> list[str]:
    def inventory(reading: Reading) -> Counter:
        return Counter((f.key, f.value) for f in reading.figures.values())

    a, b = inventory(first), inventory(second)
    differences = []
    for label, unmatched in (("draft", a - b), ("independent", b - a)):
        for (key, value), count in unmatched.items():
            differences.append(f"{label} only ({count}x) {' / '.join(key)} = {value}")
    return differences


def native_disagreements(reading: Reading, hints: str) -> list[str]:
    # Numbers in the hint coordinates are never evidence. A sign can be a
    # drawn arrow, so compare magnitude here and signed values across readings.
    positions: dict[Decimal, list[tuple[int, int]]] = {}
    issues = []
    visible = numbers(reading.markdown)
    for line in hints.splitlines():
        coords, word = line.split(" ", 1)
        x, y = map(int, coords.split(","))
        for value in numbers(word):
            positions.setdefault(value, []).append((x, y))
            # Surface possible omissions in the other direction too. Native
            # text can be hidden or an axis tick, so never insert it blindly.
            if reading.markdown and value not in visible and re.search(r"\d[.,%]\d?|[$€£¥]\d", word):
                issues.append(f"Inspect possible omission {word} at {coords}")
    if positions:
        for ident, figure in reading.figures.items():
            nearby = positions.get(abs(figure.value), [])
            if not any(abs(figure.x - x) <= 60 and abs(figure.y - y) <= 35 for x, y in nearby):
                issues.append(f"{ident} {figure.metric} {figure.printed} lacks a nearby native match")
    return issues


def reconcile(reading: Reading) -> tuple[list[dict[str, Any]], list[str]]:
    """Evaluate only explicit same-scope relationships, using printed precision."""
    calculations = []
    issues = []
    for check in reading.raw["checks"]:
        try:
            kind, scope, target, parts = check
            ids = strings(parts)
            if not isinstance(scope, str) or not scope.strip() or len(set(ids)) != len(ids) or target in ids:
                raise IncompletePage("Invalid reconciliation scope or repeated operand.")
            items = [reading.figures[i] for i in ids]
            expected = reading.figures[target] if target != "100%" else None
            reported = expected.value if expected else Decimal(100)
            allowance = expected.tolerance if expected else Decimal(0)
            if kind == "sum" and len(items) >= 2:
                units = {f.key[-1] for f in items}
                if units != {expected.key[-1] if expected else "percent"}:
                    raise IncompletePage("Inconsistent units in a sum.")
                calculated = sum(f.value for f in items)
                allowance += sum(f.tolerance for f in items)
            elif kind == "share" and len(items) == 2 and expected and expected.key[-1] == "percent":
                part, total = items
                if part.key[-1] != total.key[-1] or total.value <= total.tolerance:
                    raise IncompletePage("Unusable percentage denominator or units.")
                calculated = 100 * part.value / total.value
                allowance += (100 * part.tolerance + abs(calculated) * total.tolerance) / (total.value - total.tolerance)
            else:
                raise IncompletePage("Invalid arithmetic relationship.")
        except IncompletePage:
            raise
        except (KeyError, TypeError, ValueError) as exc:
            raise IncompletePage("Invalid figure references in arithmetic check.") from exc
        matches = abs(calculated - reported) <= allowance
        calculations.append({
            "scope": scope, "kind": kind, "parts": [f.printed for f in items],
            "calculated": str(calculated), "reported": str(reported) if expected else None,
            "expected_total": None if expected else "100%", "rounding_allowance": str(allowance),
            "within_rounding": matches,
        })
        if not matches:
            issues.append(f"{scope} does not reconcile within printed precision ({calculated} vs {reported}).")
    return calculations, issues


def check_tables(reading: Reading, counts: Counter[Decimal]) -> None:
    # Catch a correct inventory paired with a misplaced Markdown cell. Only
    # enforce exact axis labels and unique values. The visual review handles
    # abbreviated labels, compound headings, and repeated values.
    unique = {abs(f.value): f for f in reading.figures.values() if counts[abs(f.value)] == 1}
    lines = (line.strip() for line in reading.markdown.splitlines())
    for table, lines_in_group in groupby(lines, key=lambda line: line.count("|") >= 2):
        if not table:
            continue
        rows = [line.strip("|").split("|") for line in lines_in_group]
        if len(rows) < 3 or not all(re.fullmatch(r"\s*:?-+:?\s*", cell) for cell in rows[1]):
            continue
        headers = [normalized(cell) for cell in rows[0]]
        axes = set(headers[1:]) | {normalized(row[0]) for row in rows[2:]}
        for row in rows[2:]:
            for header, cell in zip(headers[1:], row[1:]):
                for match in NUMBER.finditer(cell):
                    value = amount(match.group())
                    figure = unique.get(value)
                    if figure is None:
                        continue
                    labels = set(figure.key[:4]) - {""}
                    wrong = (labels & axes) - {normalized(row[0]), header}
                    if wrong:
                        raise IncompletePage(f"Misplaced table value {figure.printed} for {figure.metric[:100]}.")
                    sign = re.search(r"([+↑↓−-])\s*[$€£¥]?\s*$", cell[:match.start()])
                    if sign and value and (sign[1] in "↓−-") != (figure.value < 0):
                        raise IncompletePage(f"Inconsistent direction for {figure.metric[:100]}.")


def check_body(reading: Reading) -> None:
    # The Markdown is what consumers see. An accurate side record cannot make
    # up for a figure or an entire panel absent from that body.
    body = normalized(reading.markdown)
    for kind, anchors in (("panel heading", reading.panels), ("note", reading.notes)):
        for anchor in anchors:
            phrase = normalized(anchor)
            if not phrase or phrase not in body:
                raise IncompletePage(f"Missing {kind} in Markdown ({anchor[:100]}).")
    values = numbers(reading.markdown)
    if not reading.figures and len(re.findall(r"\d+(?:\.\d+|\s*%|,\d{3})", reading.markdown)) >= 4:
        raise IncompletePage("Quantitative Markdown has no figure inventory.")
    check_tables(reading, values)
    for figure in reading.figures.values():
        if not values[abs(figure.value)]:
            raise IncompletePage(f"Missing printed figure {figure.printed} for {figure.metric[:100]}.")
        values[abs(figure.value)] -= 1


def check_coverage(final: Reading, anchors: list[str], draft: Reading, blind: Reading) -> None:
    body = normalized(final.markdown)
    # Aliases are optional evidence for reworded passages. A malformed alias
    # must never invalidate a heading or note we can already see in the body.
    unresolved = {}
    for anchor in anchors:
        phrase = normalized(anchor)
        if not phrase or phrase not in body:
            unresolved[anchor] = phrase

    if unresolved:
        aliases = final.raw.get("aliases", [])
        malformed = not isinstance(aliases, list)
        if malformed:
            aliases = []
        for pair in aliases:
            if not isinstance(pair, list) or len(pair) != 2:
                malformed = True
                continue
            try:
                original, excerpt = strings(pair)
            except IncompletePage:
                malformed = True
                continue
            if not unresolved.get(original):
                continue
            # Require the promised exact excerpt, including signs and units
            # that normalization would otherwise strip.
            if not normalized(excerpt) or excerpt not in final.markdown:
                malformed = True
                continue
            del unresolved[original]

        if unresolved:
            anchor = next(iter(unresolved))
            kind = "note" if anchor in draft.notes or anchor in blind.notes else "panel heading"
            detail = " Unusable coverage aliases were ignored." if malformed else ""
            raise IncompletePage(f"Could not verify {kind} in Markdown ({anchor[:100]}).{detail}")

    # Do not allow adjudication to silently drop printed amounts both readers
    # saw, even if they used different labels. Location/assignment conflicts
    # are separate from this minimum coverage check.
    def magnitudes(reading: Reading) -> Counter:
        return Counter(abs(f.value) for f in reading.figures.values())

    agreed = magnitudes(draft) & magnitudes(blind)
    missing = agreed - magnitudes(final)
    if missing:
        raise IncompletePage(f"Missing agreed figure ({next(iter(missing))}).")
    if (draft.figures or blind.figures) and not final.figures:
        raise IncompletePage("Quantitative reading lost all its figures.")
    if (draft.panels or blind.panels) and not final.panels:
        raise IncompletePage("Missing panel inventory.")
    # A third reading can correct a disputed label. It cannot swap figures
    # already assigned to the same labelled cells by both earlier readings.
    def by_label(reading: Reading) -> dict[tuple[str, ...], set[Decimal]]:
        assignments = defaultdict(set)
        for f in reading.figures.values():
            assignments[f.key].add(f.value)
        return assignments

    first, second = by_label(draft), by_label(blind)
    for figure in final.figures.values():
        values = first.get(figure.key)
        if values and values == second.get(figure.key) and figure.value not in values:
            raise IncompletePage(f"Changed agreed assignment for {figure.metric[:100]} ({figure.period[:60]}).")
    if draft.raw["checks"] and blind.raw["checks"] and not final.raw["checks"]:
        raise IncompletePage("Missing arithmetic checks in the final reading.")

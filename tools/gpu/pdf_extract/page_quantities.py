# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Compare labelled visual observations with the adjacent printed breakdown."""

from __future__ import annotations

import re
from collections import defaultdict
from dataclasses import dataclass
from decimal import Decimal

from page_markdown import Observation, content_lines, table_rows, visual_observations


@dataclass(frozen=True)
class Conflict:
    observation: Observation
    statement: str
    label: str
    printed: str
    claimed: str
    record: str
    comparable: bool = True


@dataclass(frozen=True)
class Quantity:
    unit: str
    low: Decimal | None
    high: Decimal | None
    operator: str

    def contradicts(self, other: Quantity) -> bool:
        if self.unit != other.unit:
            return False
        if self.low == self.high and other.low == other.high and self.low is not None and other.low is not None:
            # Printed precision may differ between a legend and a caption.
            a, b = self.low.as_tuple().exponent, other.low.as_tuple().exponent
            if a != b and abs(self.low - other.low) <= Decimal("0.5").scaleb(max(a, b)):
                return False
        for left, right in ((self, other), (other, self)):
            if left.high is None or right.low is None:
                continue
            if left.high < right.low:
                return True
            if left.high == right.low and (left.operator == "<" or right.operator == ">"):
                return True
        return False


# Leave ambiguous separators and conversions to the image reader. In
# particular, a number of coloured marks is not necessarily a percentage.
_NUMBER = r"[+−-]?\d{1,24}(?:\.\d{1,12})?"
_VALUE = re.compile(
    rf"(?P<op><=|>=|[<>≤≥~≈]|about|approximately)?\s*(?P<currency>[A-Z]{{0,3}}[$€£¥])?"
    rf"\s*(?P<first>{_NUMBER})(?:\s*%?\s*(?:–|—|-|to)\s*(?P<last>{_NUMBER}))?"
    r"\s*(?P<unit>%|‰|[a-zA-Z°]+(?:/[a-zA-Z]+)?)?"
)
_LINK = re.compile(r"\s*(?:[:=]|\bis\b|\bat\b|\brepresents\b|\baccounts for\b|\bshows\b)\s*", re.I)


def _quantity(text: str, default_unit: str = "") -> Quantity | None:
    ratio = re.fullmatch(r"(\d{1,12}) (?:out of|of) (\d{1,12})", text.strip())
    if ratio and int(ratio[2]) > 0:
        share = Decimal(ratio[1]) * 100 / Decimal(ratio[2])
        return Quantity("%", share, share, "")
    match = _VALUE.fullmatch(text.strip())
    if not match:
        return None
    op = match["op"] or ""
    first = Decimal(match["first"].replace("−", "-"))
    low = high = first
    if match["last"]:
        high = Decimal(match["last"].replace("−", "-"))
        if op or high < low:
            return None
    elif op in ("<", "<=", "≤"):
        low = None
    elif op in (">", ">=", "≥"):
        high = None
    elif op:
        # A rounded estimate can agree with more precise printed data.
        half = Decimal("0.5").scaleb(first.as_tuple().exponent)
        low, high = first - half, first + half
    unit = (match["currency"] or "") + (match["unit"] or default_unit)
    return Quantity(unit, low, high, op)


def _plain(text: str) -> str:
    return " ".join(text.replace("**", "").strip(" \t•*:").removeprefix("- ").split())


def _pair(line: str) -> tuple[str, str] | None:
    line = _plain(line)
    if "|" in line:
        return None
    parts = _LINK.split(line, maxsplit=1)
    if len(parts) == 2 and parts[0] and _quantity(parts[1]):
        return parts[0], parts[1]
    # A legend may put the value on either side of its label. Don't
    # interpret a time series or a compound sentence as one measurement.
    first = _VALUE.match(line)
    if first and first.end() < len(line) and line[first.end()].isspace():
        return line[first.end():].strip(), first[0]
    number = re.search(r"(?<!\S)(?=[<>≤≥~≈$€£¥+−\d-])", line)
    if number and number.start() and _quantity(line[number.start():]):
        return line[:number.start()].rstrip(), line[number.start():]
    return None


def _statements(text: str) -> list[str]:
    return [s.strip().rstrip(".,") for s in re.split(r"[;\n]|(?<=[.!?,])\s+", text) if s.strip()]


def printed_records(text: str) -> list[str]:
    return [" | ".join(cells) for _, cells in table_rows(text)] + [
        part for part in _statements(text) if "|" not in part
    ]


def _adjacent(markdown: str, obs: Observation) -> list[str]:
    # Examine just the neighbouring blocks. Never cross another observation,
    # a heading, a code block or a whole section to find a matching number.
    blocks = []
    for side, reverse in ((markdown[:obs.start], True), (markdown[obs.end:], False)):
        chunks = re.split(r"\n[ \t]*\n", side.strip("\n"))
        block = chunks[-1 if reverse else 0]
        if not block or next(visual_observations(block), None):
            continue
        lines = []
        for _, line in content_lines(block):
            if line.startswith("#"):
                if not reverse:
                    break
                lines.clear()
            else:
                lines.append(line)
        if lines:
            blocks.append("".join(lines))
    return blocks


def numeric_conflicts(markdown: str) -> list[Conflict]:
    conflicts = []
    for obs in visual_observations(markdown):
        if not any(c.isdecimal() for c in obs.text):
            continue
        values = defaultdict(list)
        for block in _adjacent(markdown, obs):
            lines = {offset: line.strip() for offset, line in content_lines(block)}
            headers = {}
            previous = ""
            for offset, line in lines.items():
                headers[offset] = previous
                previous = line
            for offset, cells in table_rows(block):
                if len(cells) != 2:
                    continue
                header = headers[offset].strip("|").split("|")[-1].strip()
                unit = "%" if header == "%" or "(%)" in header else ""
                record = " | ".join(cells)
                values[_plain(cells[0]).casefold()].append((_plain(cells[1]), unit, record))
            for line in _statements(block):
                pair = _pair(line)
                if pair:
                    values[pair[0].casefold()].append((pair[1], "", line))
        # Without a reliable mapping from marks to labels, warn about a
        # redundant count instead of comparing unrelated quantities.
        shares = sum("%" in value or unit == "%" for group in values.values() for value, unit, _ in group)
        if shares >= 2 and re.search(r"\b\d+\s+(?:\w+\s+){0,2}(?:dots|circles|icons|squares|symbols|marks)\b",
                                     obs.text, re.I):
            conflicts.append(Conflict(obs, obs.text, "", "", "", "", comparable=False))
        for statement in _statements(obs.text):
            pair = _pair(statement)
            if not pair:
                continue
            label, claimed = pair
            matches = values.get(label.casefold(), [])
            if len(matches) != 1 or not any(c.isalpha() for c in label):
                continue
            printed, unit, record = matches[0]
            left, right = _quantity(printed, unit), _quantity(claimed)
            if left and right and left.contradicts(right):
                conflicts.append(Conflict(obs, statement, label, printed, claimed, record))
    return conflicts

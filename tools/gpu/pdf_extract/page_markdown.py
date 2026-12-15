# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

import re
from collections.abc import Iterator
from dataclasses import dataclass


def page_section(number: int, markdown: str) -> str:
    """One page of output. Infumap splits pages on these 0-based markers."""
    return f"{{{number - 1}}}--------\n\n{markdown}"


def content_lines(markdown: str) -> Iterator[tuple[int, str]]:
    """Offsets into the original Markdown, excluding code examples."""
    fence = ""
    offset = 0
    for line in markdown.splitlines(keepends=True):
        start = offset
        offset += len(line)
        if line.startswith(("    ", "\t")):
            continue
        stripped = line.strip()
        if fence:
            if stripped.startswith(fence) and not stripped.strip(fence[0]):
                fence = ""
        elif match := re.match(r"`{3,}|~{3,}", stripped):
            fence = match[0]
        else:
            yield start, line


def _cells(line: str) -> list[str]:
    return [cell.strip() for cell in re.split(r"(?<!\\)\|", line.strip().removeprefix("|").removesuffix("|"))]


def _separator(cells: list[str]) -> bool:
    return len(cells) >= 2 and all(re.fullmatch(r":?-+:?", cell) for cell in cells)


_OBSERVATIONS = re.compile(r"(?:\*\*Visual observations:?\*\*:?|#{1,6} +Visual observations:?)(?=\s|$)", re.I)


@dataclass(frozen=True)
class Observation:
    start: int  # Includes the heading.
    end: int
    text: str   # Excludes the heading.


def visual_observations(markdown: str) -> Iterator[Observation]:
    """Locate the labelled paragraph without absorbing later page content."""
    start = body = None
    end = 0
    for offset, line in content_lines(markdown):
        label = _OBSERVATIONS.match(line)
        # A gap in content_lines crosses code. Never interpret code as
        # commentary, even when it contains an example of the heading.
        if offset != end or label or line.startswith("#") or (body is not None and not line.strip()):
            if body is not None:
                yield Observation(start, end, markdown[body:end].strip())
            start = body = None
        if label:
            start = offset
        if start is not None and body is None:
            pos = label.end() if label else 0
            if line[pos:].strip():
                body = offset + pos
        end = offset + len(line)
    if body is not None:
        yield Observation(start, end, markdown[body:end].strip())


def figure_comparison_text(markdown: str) -> str:
    """Preserve whole Markdown blocks, including list nesting and diagram spacing."""
    plain = {start for start, _ in content_lines(markdown)}
    normalized = []
    previous = []
    columns = 0
    offset = 0
    skip_blank = False
    for line in markdown.splitlines(keepends=True):
        is_content = offset in plain
        offset += len(line)
        # The optional label can occupy its own paragraph. Ignore only
        # that label and its extra blank line, never the observation itself.
        if is_content and _OBSERVATIONS.fullmatch(line.rstrip()):
            skip_blank = not normalized or not normalized[-1]
            previous = []
            columns = 0
            continue
        if skip_blank:
            skip_blank = False
            if not line.strip():
                continue
        # Pipes and dashes can also be connectors in a preformatted diagram.
        simple = is_content and "|" in line and "\\|" not in line and "`" not in line
        cells = _cells(line) if simple else []
        if len(cells) != columns:
            columns = 0
        if not columns and len(previous) == len(cells) and _separator(cells):
            columns = len(cells)
            normalized[-1] = _comparison_row(normalized[-1], previous)
            cells = ["---"] * columns
        normalized.append(_comparison_row(line, cells) if columns else line.rstrip("\r\n"))
        previous = cells
    return "\n\n" + "\n".join(normalized).strip("\n") + "\n\n"


def _comparison_row(line: str, cells: list[str]) -> str:
    indent = line[:len(line) - len(line.lstrip())]
    return indent + "|" + "|".join(cells) + "|"


def table_rows(markdown: str) -> Iterator[tuple[int, list[str]]]:
    """Pair each body row with the offset of its table's separator."""
    table = None
    columns = 0
    end = 0
    for start, line in content_lines(markdown):
        if start != end or "|" not in line:
            table = None
            columns = 0
        end = start + len(line)
        if "|" in line:
            cells = _cells(line)
            if len(cells) == columns and _separator(cells):
                table = start
            elif table is not None:
                yield table, cells
            columns = len(cells)


def incomplete_table_headers(markdown: str) -> Iterator[str]:
    # Blank stub headings are common. Gaps among data columns or a
    # repeated parent above a second tier merit checking against the image.
    # Never promote a possible data row into the header by guessing.
    previous = header = ""
    end = 0
    for start, line in content_lines(markdown):
        if start != end:
            previous = header = ""
        end = start + len(line)
        if "|" in header and "|" in previous and "|" in line:
            rule = _cells(previous)
            if _separator(rule):
                labels, row = _cells(header), _cells(line)
                data = labels[1:]
                if (len(labels) != len(rule) or not all(data)
                        or (not row[0] and len(set(data)) < len(data) and sum(map(bool, row)) >= 2)):
                    yield header.strip()
        header, previous = previous, line

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

import re
from collections.abc import Iterator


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

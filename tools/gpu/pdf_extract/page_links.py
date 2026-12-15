# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Recover web destinations from PDF annotations without opening them."""

from __future__ import annotations

import ctypes
import math
import re
from collections import defaultdict
from collections.abc import Iterator
from contextlib import ExitStack, closing
from urllib.parse import quote, urlsplit

import pypdfium2 as pdfium

from page_markdown import content_lines

raw = pdfium.raw
MAX_ANNOTATIONS = 1024
MAX_LINKS = 64
MAX_URI_BYTES = 4096
MAX_LABEL_CHARS = 1024
HIDDEN = raw.FPDF_ANNOT_FLAG_HIDDEN | raw.FPDF_ANNOT_FLAG_INVISIBLE | raw.FPDF_ANNOT_FLAG_NOVIEW


def _web_address(page: pdfium.PdfPage, annotation) -> str | None:
    link = raw.FPDFAnnot_GetLink(annotation)
    action = raw.FPDFLink_GetAction(link) if link else None
    if not action or raw.FPDFAction_GetType(action) != raw.PDFACTION_URI:
        return None
    size = raw.FPDFAction_GetURIPath(page.pdf, action, None, 0)
    if not 1 < size <= MAX_URI_BYTES:
        return None
    buf = ctypes.create_string_buffer(size)
    if raw.FPDFAction_GetURIPath(page.pdf, action, buf, size) != size:
        return None
    try:
        uri = buf.raw.removesuffix(b"\0").decode("utf-8")
        if not uri.isprintable() or uri != uri.strip() or "\\" in uri:
            return None
        parsed = urlsplit(uri)
        if (parsed.scheme not in ("https", "http") or not parsed.hostname or parsed.username is not None
                or " " in parsed.netloc or parsed.port == 0):
            return None
    except ValueError:
        return None
    # Keep the original query and escapes. A destination must not be able
    # to close a Markdown link, introduce a table cell or inject a new line.
    return quote(uri, safe=":/?#[]@!$&'*,;=+%")


def page_links(page: pdfium.PdfPage) -> dict[str, list[str]]:
    """Map each distinct web destination to text inside its link rectangles."""
    links = {}
    count = raw.FPDFPage_GetAnnotCount(page)
    if count <= 0:
        return links
    left, bottom, right, top = page.get_bbox()
    with ExitStack() as stack:
        text = None
        for index in range(min(count, MAX_ANNOTATIONS)):
            if len(links) >= MAX_LINKS:
                break
            annotation = raw.FPDFPage_GetAnnot(page, index)
            if not annotation:
                continue
            try:
                if (raw.FPDFAnnot_GetSubtype(annotation) != raw.FPDF_ANNOT_LINK
                        or raw.FPDFAnnot_GetFlags(annotation) & HIDDEN):
                    continue
                rect = raw.FS_RECTF()
                if not raw.FPDFAnnot_GetRect(annotation, ctypes.byref(rect)):
                    continue
                bounds = rect.left, rect.bottom, rect.right, rect.top
                if not all(map(math.isfinite, bounds)):
                    continue
                if max(left, rect.left) >= min(right, rect.right) or max(bottom, rect.bottom) >= min(top, rect.top):
                    continue
                address = _web_address(page, annotation)
                if not address:
                    continue
                labels = links.setdefault(address, [])
                try:
                    if text is None:
                        text = stack.enter_context(closing(page.get_textpage()))
                    label = " ".join(text.get_text_bounded(*bounds).split())
                except (pdfium.PdfiumError, ValueError, OverflowError):
                    # The destination is still useful on a scan or damaged text layer.
                    continue
                if 0 < len(label) <= MAX_LABEL_CHARS and label not in labels:
                    labels.append(label)
            finally:
                raw.FPDFPage_CloseAnnot(annotation)
    return links


# Do not turn text inside a code span, image or URL into a nested link.
_INLINE = re.compile(
    r"`[^`\n]*`|!?\[([^\[\]\n]+)\]\((?:[^()\n]|\([^()\n]*\))*\)|https?://[^\s<>]+"
)


def _matches(lines: list[tuple[int, str]], label: str) -> Iterator[tuple[int, int, str]]:
    # Allow whitespace changes within a label. Never rewrite the visible
    # wording using text from the annotation rectangle.
    pattern = re.compile(r"(?<!\w)" + r"\s+".join(map(re.escape, label.split())) + r"(?!\w)")
    for offset, line in lines:
        start = 0
        for link in _INLINE.finditer(line):
            for match in pattern.finditer(line, start, link.start()):
                yield offset + match.start(), offset + match.end(), match[0]
            if link[1] and not link[0].startswith("!") and pattern.fullmatch(link[1]):
                yield offset + link.start(), offset + link.end(), link[1]
            start = link.end()
        for match in pattern.finditer(line, start):
            yield offset + match.start(), offset + match.end(), match[0]


def restore_links(markdown: str, links: dict[str, list[str]]) -> str:
    if not links:
        return markdown

    # A reader can echo a prose caption as its own destination. Remove that
    # placeholder even if wrapping prevents matching the annotation below.
    for offset, line in reversed(list(content_lines(markdown))):
        for link in reversed(list(_INLINE.finditer(line))):
            label = link[1]
            if label and " " in label and link[0] == f"[{label}]({label})":
                markdown = markdown[:offset + link.start()] + label + markdown[offset + link.end():]

    # A wrapped hyperlink often has one annotation per line. Do not
    # attribute a destination to an ambiguous, repeated or missing label.
    destinations = defaultdict(set)
    for address, labels in links.items():
        label = " ".join(labels)
        if len(label) <= MAX_LABEL_CHARS and any(ch.isalnum() for ch in label):
            destinations[label].add(address)

    lines = list(content_lines(markdown))
    replacements = []
    for label, addresses in destinations.items():
        if len(addresses) != 1 or any(ch in label for ch in "[]|`\\"):
            continue
        address = next(iter(addresses))
        matches = _matches(lines, label)
        match = next(matches, None)
        if match and next(matches, None) is None:
            replacements.append((*match, address))

    # Overlapping candidate labels are ambiguous too. Preserve both
    # destinations in the page list rather than nesting links.
    for start, end, label, address in sorted(replacements, reverse=True):
        if sum(a < end and b > start for a, b, _, _ in replacements) == 1:
            markdown = markdown[:start] + f"[{label}]({address})" + markdown[end:]
    remaining = [url for url in links if not re.search(re.escape(url) + r"(?=$|[\s)>])", markdown)]
    if remaining:
        markdown += "\n\n**PDF links**\n\n" + "\n".join(f"- <{url}>" for url in remaining)
    return markdown

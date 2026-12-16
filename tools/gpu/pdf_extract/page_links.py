# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Recover web destinations from PDF annotations without opening them."""

from __future__ import annotations

import ctypes
import math
from urllib.parse import quote, urlsplit

import pypdfium2 as pdfium

raw = pdfium.raw
MAX_ANNOTATIONS = 1024
MAX_LINKS = 64
MAX_URI_BYTES = 4096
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


def page_links(page: pdfium.PdfPage) -> list[str]:
    """Collect distinct web destinations in annotation order."""
    links = []
    count = raw.FPDFPage_GetAnnotCount(page)
    if count <= 0:
        return links
    left, bottom, right, top = page.get_bbox()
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
            if address and address not in links:
                links.append(address)
        finally:
            raw.FPDFPage_CloseAnnot(annotation)
    return links

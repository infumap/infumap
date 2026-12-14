# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Reconstruct one physical PDF page in the service environment, without Docling."""

from __future__ import annotations

import base64
import io
import json
import math
import sys
from contextlib import closing
from typing import Any

import pypdfium2 as pdfium
from PIL import Image

from extraction_errors import (
    BackendUnavailableError,
    DocumentRejectedError,
    PDF_EXTRACTION_FAILED_ERROR_CODE,
    PDF_UNREADABLE_ERROR_CODE,
    classify_document_rejection,
    is_resource_failure,
)
from page_markdown import page_section
from page_vision import PageView, transcribe

MAX_EDGE = 2880
MAX_PIXELS = 5_400_000
MAX_NATIVE_CHARS = 24_000
MAX_HINT_CHARS = 16_000


def positioned_text(page: pdfium.PdfPage, bitmap: pdfium.PdfBitmap) -> tuple[str, bool, bool]:
    """Return word centres on the overview, a truncation flag and whether to zoom."""
    transform = bitmap.get_posconv(page)
    words = []
    length = numeric = small = 0
    word = ""
    left = top = right = bottom = 0

    def flush() -> None:
        nonlocal word, length, numeric, small
        if not word:
            return
        x = round(500 * (left + right) / bitmap.width)
        y = round(500 * (top + bottom) / bitmap.height)
        hint = f"{x},{y} {word}"
        words.append(hint)
        length += len(hint) + 1
        numeric += any(c.isdigit() for c in word)
        small += bottom - top < 18
        word = ""

    try:
        with closing(page.get_textpage()) as text:
            count = text.count_chars()
            for index in range(min(count, MAX_NATIVE_CHARS)):
                if length >= MAX_HINT_CHARS:
                    return "\n".join(words), True, True
                # The string from get_text_range can omit or insert characters.
                # Read Unicode and geometry using the same PDFium character index.
                char = chr(pdfium.raw.FPDFText_GetUnicode(text, index))
                if not char.isprintable() or char.isspace() or char == "\ufffd":
                    flush()
                    continue
                x0, y0, x1, y1 = text.get_charbox(index)
                ax, ay = transform.to_bitmap(x0, y0)
                bx, by = transform.to_bitmap(x1, y1)
                x0, x1 = max(0, min(ax, bx)), min(bitmap.width, max(ax, bx))
                y0, y1 = max(0, min(ay, by)), min(bitmap.height, max(ay, by))
                if x0 >= x1 or y0 >= y1:
                    continue
                # Separate adjacent columns even when no space was encoded.
                gap = max(x0 - right, left - x1, y0 - bottom, top - y1)
                if word and (gap > max(3, (y1 - y0) // 2) or len(word) >= 100):
                    flush()
                if not word:
                    left, top, right, bottom = x0, y0, x1, y1
                else:
                    left, top = min(left, x0), min(top, y0)
                    right, bottom = max(right, x1), max(bottom, y1)
                word += char
            flush()
    except (pdfium.PdfiumError, ValueError, OverflowError):
        # A damaged or absent text layer must not prevent reading a scan.
        return "", False, True
    truncated = count > MAX_NATIVE_CHARS
    zoom = truncated or len(words) < 10 or numeric >= 8 or small >= 12
    return "\n".join(words), truncated, zoom


def encode_view(label: str, image: Image.Image) -> PageView:
    # Prefer lossless edges for chart labels. For photos and noisy scans
    # use JPEG without colour subsampling to bound the three-view request.
    for quality in (None, 95, 85, 70, 50):
        buffer = io.BytesIO()
        if quality is None:
            image.save(buffer, "PNG", compress_level=3)
            mime = "image/png"
        else:
            image.save(buffer, "JPEG", quality=quality, subsampling=0)
            mime = "image/jpeg"
        if buffer.tell() <= 2 * 1024 * 1024:
            encoded = base64.b64encode(buffer.getbuffer()).decode("ascii")
            return PageView(label, image.width, image.height, f"data:{mime};base64,{encoded}")
    raise DocumentRejectedError(PDF_EXTRACTION_FAILED_ERROR_CODE, "The rendered page exceeds the image budget.")


def render_views(page: pdfium.PdfPage, metadata: dict[str, Any]) -> tuple[list[PageView], str]:
    width, height = page.get_size()
    if not all(math.isfinite(d) and d > 0 for d in (width, height)):
        raise DocumentRejectedError(PDF_UNREADABLE_ERROR_CODE, "Invalid PDF page dimensions.")

    def render(crop=(0, 0, 0, 0)):
        w, h = width - crop[0] - crop[2], height - crop[1] - crop[3]
        # PDFium rounds each dimension up. Leave room for that rounding.
        scale = min(MAX_EDGE / max(w, h), math.sqrt((MAX_PIXELS - 2 * MAX_EDGE - 1) / (w * h)))
        if min(w, h) * scale < 32:
            raise DocumentRejectedError(PDF_UNREADABLE_ERROR_CODE, "Extreme PDF page aspect ratio.")
        return closing(page.render(scale=scale, crop=crop))

    with render() as bitmap, bitmap.to_pil() as image:
        metadata["page_pixels"] = [image.width, image.height]
        if all(low == high for low, high in image.getextrema()):
            return [], ""
        hints, truncated, zoom = positioned_text(page, bitmap)
        metadata["native_hints_truncated"] = truncated
        metadata["native_hint_words"] = len(hints.splitlines())
        views = [encode_view("Full page", image)]

    if zoom:
        # Re-render from PDF objects. Both slide crops run from top to
        # bottom, with the overview supplying off-crop headings and legends.
        if width >= height:
            crops = [("Left", (0, 0, width * 0.42, 0)), ("Right", (width * 0.42, 0, 0, 0))]
        else:
            crops = [("Top", (0, height * 0.42, 0, 0)), ("Bottom", (0, 0, 0, height * 0.42))]
        for label, crop in crops:
            with render(crop) as bitmap, bitmap.to_pil() as image:
                views.append(encode_view(f"{label} 58% of page", image))
    return views, hints


def reconstruct(data: bytes, number: int) -> dict[str, Any]:
    metadata: dict[str, Any] = {"page_number": number, "backend": "pdfium_vlm"}
    try:
        with pdfium.PdfDocument(data) as pdf:
            metadata["page_count"] = len(pdf)
            if not 1 <= number <= len(pdf):
                raise DocumentRejectedError("pdf_page_out_of_range", f"Page {number} outside PDF of {len(pdf)} pages.")
            with closing(pdf[number - 1]) as page:
                views, hints = render_views(page, metadata)
    except pdfium.PdfiumError as exc:
        if is_resource_failure(str(exc)):
            raise BackendUnavailableError(f"PDFium failed: {exc}") from exc
        rejection = classify_document_rejection(exc) or (PDF_UNREADABLE_ERROR_CODE, f"Cannot render page {number}: {exc}")
        raise DocumentRejectedError(*rejection) from exc

    metadata["blank"] = not views
    markdown = ""
    if views:
        markdown, diagnostics = transcribe(number, views, hints)
        metadata.update(diagnostics)
    return {"markdown": page_section(number, markdown), "metadata": metadata}


if __name__ == "__main__":
    try:
        result = reconstruct(sys.stdin.buffer.read(), int(sys.argv[1]))
    except DocumentRejectedError as exc:
        result = {"error_code": exc.error_code, "message": exc.message}
    except BackendUnavailableError as exc:
        result = {"backend_error": str(exc)}
    print(json.dumps(result))

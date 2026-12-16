# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Reconstruct a physical page with PDFium and a vision model."""

from __future__ import annotations

import base64
import io
import json
import math
import sys
import time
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
from page_debug import PageDebug
from page_links import page_links
from page_markdown import page_section
from page_vision import PROMPT_VERSION, transcribe

MAX_EDGE = 2880
MAX_PIXELS = 5_400_000
MAX_TEXT_HINT_BYTES = 16_000


def encode_image(image: Image.Image) -> str:
    # Prefer lossless edges for chart labels. For photos and noisy scans
    # use JPEG without colour subsampling to bound the request.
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
            return f"data:{mime};base64,{encoded}"
    raise DocumentRejectedError(PDF_EXTRACTION_FAILED_ERROR_CODE, "The rendered page exceeds the image budget.")


def render_scale(width: float, height: float) -> float:
    if not all(math.isfinite(d) and d > 0 for d in (width, height)):
        raise DocumentRejectedError(PDF_UNREADABLE_ERROR_CODE, "Invalid PDF page dimensions.")

    # PDFium rounds each dimension up. Leave room for that rounding.
    scale = min(MAX_EDGE / max(width, height), math.sqrt((MAX_PIXELS - 2 * MAX_EDGE - 1) / (width * height)))
    if min(width, height) * scale < 32:
        raise DocumentRejectedError(PDF_UNREADABLE_ERROR_CODE, "Extreme PDF page aspect ratio.")
    return scale


def render_page(page: pdfium.PdfPage, metadata: dict) -> str | None:
    with closing(page.render(scale=render_scale(*page.get_size()))) as bitmap, bitmap.to_pil() as image:
        metadata["page_pixels"] = [image.width, image.height]
        if all(low == high for low, high in image.getextrema()):
            return None
        return encode_image(image)


def page_text_hint(page: pdfium.PdfPage) -> str:
    try:
        with closing(page.get_textpage()) as text:
            content = text.get_text_bounded(errors="replace")
    except (pdfium.PdfiumError, ValueError, OverflowError):
        # A damaged text layer must not prevent a visual reading.
        return ""

    # A byte budget also bounds the cost of text with many multibyte characters.
    content = content.replace("\r\n", "\n").replace("\x00", " ").strip()
    encoded = content[:MAX_TEXT_HINT_BYTES + 1].encode("utf-8")
    if len(encoded) <= MAX_TEXT_HINT_BYTES:
        return content
    # Don't offer a partial number or identifier as a spelling hint.
    prefix = encoded[:MAX_TEXT_HINT_BYTES].decode("utf-8", errors="ignore")
    end = len(prefix)
    while end and not prefix[end - 1].isspace():
        end -= 1
    return prefix[:end].rstrip() if end else prefix


def reconstruct(
    data: bytes, number: int, deadline: float, metadata: dict[str, Any], *, expected_model: str | None = None,
) -> dict[str, Any]:
    debug = PageDebug()
    started = time.monotonic()
    failure = None
    try:
        return read_page(data, number, deadline, metadata, debug, expected_model=expected_model)
    except Exception as exc:
        failure = exc.message if isinstance(exc, DocumentRejectedError) else type(exc).__name__
        debug.failure_code = exc.error_code if isinstance(exc, DocumentRejectedError) else type(exc).__name__
        raise
    finally:
        if number > 0:  # A count-only request has no page to evaluate.
            debug.finish(data, metadata, failure, round((time.monotonic() - started) * 1000))


def read_page(
    data: bytes, number: int, deadline: float, metadata: dict[str, Any], debug: PageDebug,
    *, expected_model: str | None = None,
) -> dict[str, Any]:
    started = time.monotonic()
    try:
        with pdfium.PdfDocument(data) as pdf:
            metadata["page_count"] = len(pdf)
            if number == 0:
                return {"page_count": len(pdf)}
            if not 1 <= number <= len(pdf):
                raise DocumentRejectedError("pdf_page_out_of_range", f"Page {number} outside PDF of {len(pdf)} pages.")
            with closing(pdf[number - 1]) as page:
                data_url = render_page(page, metadata)
                text_hint = page_text_hint(page) if data_url else ""
                metadata["text_hint_chars"] = len(text_hint)
                link_read_failed = False
                try:
                    links = page_links(page) if data_url else []
                except (pdfium.PdfiumError, ValueError, OverflowError):
                    # A broken annotation must not make the printed page unreadable.
                    links = []
                    link_read_failed = True
    except pdfium.PdfiumError as exc:
        if is_resource_failure(str(exc)):
            raise BackendUnavailableError(f"PDFium failed: {exc}") from exc
        rejection = classify_document_rejection(exc) or (PDF_UNREADABLE_ERROR_CODE, f"Cannot render page {number}: {exc}")
        raise DocumentRejectedError(*rejection) from exc
    finally:
        metadata["render_ms"] = round((time.monotonic() - started) * 1000)

    metadata["blank"] = data_url is None
    markdown = ""
    if data_url:
        markdown, diagnostics = transcribe(
            number, data_url, deadline, metadata["calls"], debug, text_hint=text_hint, expected_model=expected_model,
        )
        metadata.update(diagnostics)
        if not metadata["decorative"]:
            if links:
                markdown += "\n\n**PDF links**\n\n" + "\n".join(f"- <{url}>" for url in links)
            metadata["web_links"] = len(links)
            if link_read_failed:
                metadata["warnings"].append("Some PDF hyperlinks could not be read.")
    metadata["complete"] = True
    debug.accepted = markdown
    return {"markdown": page_section(number, markdown), "metadata": metadata}


if __name__ == "__main__":
    number = int(sys.argv[1])
    expected_model = sys.argv[3] if len(sys.argv) > 3 else None
    # Keep measurements outside the attempt so the parent can report failures
    # without retaining any partial Markdown or model replies.
    metadata = {
        "page_number": number, "backend": "pdfium_vlm", "prompt_version": PROMPT_VERSION,
        "warnings": [], "decorative": False, "calls": [],
    }
    try:
        result = reconstruct(
            sys.stdin.buffer.read(), number, float(sys.argv[2]), metadata, expected_model=expected_model,
        )
    except DocumentRejectedError as exc:
        result = {"error_code": exc.error_code, "message": exc.message, "metadata": metadata}
    except BackendUnavailableError as exc:
        result = {"backend_error": str(exc), "metadata": metadata}
    print(json.dumps(result))

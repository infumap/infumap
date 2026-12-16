# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Reconstruct a physical page with PDFium, native word evidence and a vision model."""

from __future__ import annotations

import base64
import ctypes
import io
import json
import math
import sys
import time
import unicodedata
from contextlib import closing
from typing import Any

import pypdfium2 as pdfium
from PIL import Image, ImageFilter

from extraction_errors import (
    BackendUnavailableError,
    DocumentRejectedError,
    PDF_EXTRACTION_FAILED_ERROR_CODE,
    PDF_UNREADABLE_ERROR_CODE,
    classify_document_rejection,
    is_resource_failure,
)
from page_debug import PageDebug
from page_layout import Box, Word, join_numeric_words
from page_links import page_links, restore_links
from page_markdown import page_section
from page_native import MAX_NATIVE_CHARS, consolidate
from page_vision import PROMPT_VERSION, PageView, transcribe

MAX_EDGE = 2880
MAX_PIXELS = 5_400_000
SIMPLE_EDGE = 1600
MAX_HINT_CHARS = 16_000


def pdfium_words(
    page: pdfium.PdfPage, bitmap: pdfium.PdfBitmap, metadata: dict,
) -> tuple[list[Word], bool]:
    transform = bitmap.get_posconv(page)
    native = []
    word = ""
    turn = 0
    baseline = None
    space_before = " "
    left = top = right = bottom = 0

    def flush() -> None:
        nonlocal word, space_before
        if not word:
            return
        box = (left, top, right, bottom)
        native.append(Word(word, box, space_before, weak="\ufffd" in word, turn=turn, baseline=baseline))
        space_before = " "
        word = ""

    try:
        with closing(page.get_textpage()) as text:
            count = text.count_chars()
            rotation = page.get_rotation() // 90
            matrix = pdfium.raw.FS_MATRIX()
            ox, oy = ctypes.c_double(), ctypes.c_double()
            for index in range(min(count, MAX_NATIVE_CHARS)):
                # The string from get_text_range can omit or insert characters.
                # Read Unicode and geometry using the same PDFium character index.
                char = chr(pdfium.raw.FPDFText_GetUnicode(text, index))
                # Preserve the location of undecodable glyphs until we can
                # look for a clean word at the same place in Docling.
                if unicodedata.category(char) == "Co":
                    char = "\ufffd"
                if not char.isprintable() or char.isspace():
                    flush()
                    if char in "\u00a0\u2009\u202f":
                        space_before = char
                    continue
                x0, y0, x1, y1 = text.get_charbox(index)
                ax, ay = transform.to_bitmap(x0, y0)
                bx, by = transform.to_bitmap(x1, y1)
                x0, x1 = max(0, min(ax, bx)), min(bitmap.width, max(ax, bx))
                y0, y1 = max(0, min(ay, by)), min(bitmap.height, max(ay, by))
                if x0 >= x1 or y0 >= y1:
                    continue
                # The text matrix is in PDF coordinates (y up). The bitmap
                # already includes the page's clockwise display rotation.
                direction = rotation
                if pdfium.raw.FPDFText_GetMatrix(text, index, ctypes.byref(matrix)):
                    angle = math.atan2(matrix.b, matrix.a)
                    if math.isfinite(angle):
                        direction = (rotation - round(angle / (math.pi / 2))) % 4
                # Separate adjacent columns even when no space was encoded.
                gap = max(x0 - right, left - x1, y0 - bottom, top - y1)
                height = x1 - x0 if direction % 2 else y1 - y0
                if word and (turn != direction or gap > max(3, height // 2) or len(word) >= 100):
                    flush()
                if not word:
                    turn = direction
                    baseline = None
                    if pdfium.raw.FPDFText_GetCharOrigin(text, index, ctypes.byref(ox), ctypes.byref(oy)):
                        x, y = transform.to_bitmap(ox.value, oy.value)
                        baseline = (y, -x, -y, x)[turn]
                    left, top, right, bottom = x0, y0, x1, y1
                else:
                    left, top = min(left, x0), min(top, y0)
                    right, bottom = max(right, x1), max(bottom, y1)
                word += char
            flush()
    except (pdfium.PdfiumError, ValueError, OverflowError):
        # A damaged or absent text layer must not prevent reading a scan.
        return [], False

    joined = join_numeric_words(native)
    metadata["numeric_joins"] = len(native) - len(joined)
    return joined, count > MAX_NATIVE_CHARS


def positioned_text(native: list[Word], image: Image.Image) -> tuple[str, bool, list[Box]]:
    """Limit the prompt size while retaining the position of each word."""
    words, boxes = [], []
    length = 0
    for token in native:
        if "\ufffd" in token.text:
            continue
        left, top, right, bottom = token.box
        x = round(500 * (left + right) / image.width)
        y = round(500 * (top + bottom) / image.height)
        hint = f"{x},{y} {token.text}"
        length += len(hint) + 1
        if length > MAX_HINT_CHARS:
            return "\n".join(words), True, boxes
        words.append(hint)
        boxes.append(token.box)
    return "\n".join(words), False, boxes


def simple_layout(image: Image.Image, boxes: list[Box]) -> bool:
    # Scans, dense text and even a single small note get the full pixel budget.
    edge = max(image.size)
    if not 1 <= len(boxes) <= 80 or edge <= SIMPLE_EDGE:
        return False
    if any((bottom - top) * SIMPLE_EDGE < 12 * edge for _, top, _, bottom in boxes):
        return False
    # Sparse native text can surround a raster chart. Count high-contrast
    # edges outside the text, allowing a few simple rules or a small logo.
    with image.convert("L") as gray, gray.filter(ImageFilter.FIND_EDGES) as detail:
        for left, top, right, bottom in boxes:
            detail.paste(0, (left - 2, top - 2, right + 2, bottom + 2))
        with detail.crop((1, 1, image.width - 1, image.height - 1)) as interior:
            return sum(interior.histogram()[64:]) < 0.002 * image.width * image.height


def encode_view(image: Image.Image) -> PageView:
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
            return PageView(image.width, image.height, f"data:{mime};base64,{encoded}")
    raise DocumentRejectedError(PDF_EXTRACTION_FAILED_ERROR_CODE, "The rendered page exceeds the image budget.")


def render_scale(width: float, height: float) -> float:
    if not all(math.isfinite(d) and d > 0 for d in (width, height)):
        raise DocumentRejectedError(PDF_UNREADABLE_ERROR_CODE, "Invalid PDF page dimensions.")

    # PDFium rounds each dimension up. Leave room for that rounding.
    scale = min(MAX_EDGE / max(width, height), math.sqrt((MAX_PIXELS - 2 * MAX_EDGE - 1) / (width * height)))
    if min(width, height) * scale < 32:
        raise DocumentRejectedError(PDF_UNREADABLE_ERROR_CODE, "Extreme PDF page aspect ratio.")
    return scale


def render_page(
    page: pdfium.PdfPage, data: bytes, number: int, deadline: float, metadata: dict[str, Any],
) -> tuple[PageView | None, str]:
    with closing(page.render(scale=render_scale(*page.get_size()))) as bitmap, bitmap.to_pil() as image:
        metadata["page_pixels"] = [image.width, image.height]
        if all(low == high for low, high in image.getextrema()):
            return None, ""
        primary, limited = pdfium_words(page, bitmap, metadata)
        native = consolidate(data, number, image, primary, deadline, metadata)
        hints, truncated, boxes = positioned_text(native, image)
        comparison = metadata["native_comparison"]
        truncated = limited or truncated or (comparison["status"] == "ok" and comparison["truncated"])
        metadata["native_hints_truncated"] = truncated
        metadata["native_hint_words"] = len(boxes)
        if not truncated and not comparison["conflicts"] and simple_layout(image, boxes):
            image.thumbnail((SIMPLE_EDGE, SIMPLE_EDGE), Image.Resampling.LANCZOS)
        return encode_view(image), hints


def reconstruct(data: bytes, number: int, deadline: float, metadata: dict[str, Any]) -> dict[str, Any]:
    debug = PageDebug()
    started = time.monotonic()
    failure = None
    try:
        return read_page(data, number, deadline, metadata, debug)
    except Exception as exc:
        failure = exc.message if isinstance(exc, DocumentRejectedError) else type(exc).__name__
        debug.failure_code = exc.error_code if isinstance(exc, DocumentRejectedError) else type(exc).__name__
        raise
    finally:
        if number > 0:  # A count-only request has no page to evaluate.
            metadata["attempts"] = len(metadata["calls"])
            debug.finish(data, metadata, failure, round((time.monotonic() - started) * 1000))


def read_page(
    data: bytes, number: int, deadline: float, metadata: dict[str, Any], debug: PageDebug,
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
                view, hints = render_page(page, data, number, deadline, metadata)
                try:
                    links = page_links(page) if view else {}
                except (pdfium.PdfiumError, ValueError, OverflowError):
                    # A broken annotation must not make the printed page unreadable.
                    links = {}
                    metadata["link_read_failed"] = True
    except pdfium.PdfiumError as exc:
        if is_resource_failure(str(exc)):
            raise BackendUnavailableError(f"PDFium failed: {exc}") from exc
        rejection = classify_document_rejection(exc) or (PDF_UNREADABLE_ERROR_CODE, f"Cannot render page {number}: {exc}")
        raise DocumentRejectedError(*rejection) from exc
    finally:
        metadata["render_ms"] = round((time.monotonic() - started) * 1000)

    metadata["blank"] = view is None
    metadata["views"] = [{"label": "Full page", "width": view.width, "height": view.height}] if view else []
    markdown = ""
    if view:
        markdown, diagnostics = transcribe(number, view, hints, deadline, metadata["calls"], debug)
        metadata.update(diagnostics)
        debug.reading = markdown
        debug.warning_count = len(metadata["warnings"])
        if not metadata["decorative"]:
            markdown = restore_links(markdown, links)
            metadata["web_links"] = len(links)
            if metadata.get("link_read_failed"):
                metadata["warnings"].append("Some PDF hyperlinks could not be read.")
    metadata["complete"] = True
    debug.accepted = markdown
    return {"markdown": page_section(number, markdown), "metadata": metadata}


if __name__ == "__main__":
    number = int(sys.argv[1])
    # Keep measurements outside the attempt so the parent can report failures
    # without retaining any partial Markdown or model replies.
    metadata = {
        "page_number": number, "backend": "pdfium_vlm", "prompt_version": PROMPT_VERSION,
        "warnings": [], "attempts": 0, "decorative": False, "calls": [],
    }
    try:
        result = reconstruct(sys.stdin.buffer.read(), number, float(sys.argv[2]), metadata)
    except DocumentRejectedError as exc:
        result = {"error_code": exc.error_code, "message": exc.message, "metadata": metadata}
    except BackendUnavailableError as exc:
        result = {"backend_error": str(exc), "metadata": metadata}
    print(json.dumps(result))

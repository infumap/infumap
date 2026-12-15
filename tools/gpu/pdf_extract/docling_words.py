# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Read native word cells in the Docling environment, without its ML pipeline."""

import io
import json
import math
import signal
import sys


def extract(number: int, width: int, height: int, limit: int) -> dict:
    from docling_core.types.doc.page import PdfCellRenderingMode
    from docling_parse.pdf_parser import ContentConfig, ContentLevel, DoclingPdfParser

    config = ContentConfig(
        char_cells_content_level=ContentLevel.COMPUTE,
        line_cells_content_level=ContentLevel.SKIP,
        shapes_content_level=ContentLevel.SKIP,
        bitmaps_content_level=ContentLevel.SKIP,
        include_bitmap_bytes=False,
    )
    parser = DoclingPdfParser()
    doc = parser.load(io.BytesIO(sys.stdin.buffer.read()), lazy=True, content_config=config)
    try:
        page = doc.get_page(number)
        # Docling sanitizes page rotation during decoding. Word cells and
        # the crop rectangle use the same bottom-left coordinate system.
        crop = page.dimension.crop_bbox
        sx, sy = width / crop.width, height / crop.height
        if not (sx > 0 and sy > 0 and math.isclose(sx, sy, rel_tol=0.01)):
            return {"status": "geometry"}

        words = []
        truncated = False
        for cell in page.word_cells:
            if cell.rendering_mode == PdfCellRenderingMode.ONLY_CLIPPING:
                continue
            text = " ".join(cell.text.split())
            if not text or not text.isprintable():
                continue
            if len(text) > limit:
                truncated = True
                break
            box = cell.to_bounding_box()
            left = max(0, round((box.l - crop.l) * sx))
            right = min(width, round((box.r - crop.l) * sx))
            top = max(0, round((crop.t - box.t) * sy))
            bottom = min(height, round((crop.t - box.b) * sy))
            if left >= right or top >= bottom:
                continue
            # Read direction from the original quadrilateral. Its axis-aligned
            # bounding box cannot distinguish a vertical caption from a column.
            turn = -round(cell.rect.angle_360 / 90) % 4
            # Invisible words can belong to an OCR layer over a scan. They
            # can corroborate hints but cannot establish visible omissions.
            hidden = cell.rendering_mode == PdfCellRenderingMode.INVISIBLE
            words.append((text, (left, top, right, bottom), hidden, turn))
            limit -= len(text)
        return {"status": "ok", "words": words, "truncated": truncated}
    finally:
        doc.unload()


if __name__ == "__main__":
    # Also bound native work if cancellation kills our parent mid-decode.
    signal.alarm(int(sys.argv[1]))
    print(json.dumps(extract(*map(int, sys.argv[2:])), allow_nan=False))

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Content-free reading measurements and parent timings, including killed workers."""

from __future__ import annotations

import asyncio
import logging
import time
from typing import Any

LOGGER = logging.getLogger("uvicorn.error")
READER_REVISION = "text_hint_2"


def call_summary(call: dict) -> str:
    # Never log a prompt, a model reply, or text from a validation error.
    cost = f"{call.get('prompt_tokens', '?')}/{call.get('completion_tokens', '?')}tok"
    server = f"{call.get('prompt_ms', '?')}/{call.get('predicted_ms', '?')}ms"
    fields = ("image_tokens", "reasoning_effort", "reasoning_tokens", "markdown_chars", "validation")
    details = "".join(f",{key}={call[key]}" for key in fields if key in call)
    return (f"{call['attempt']}:{call['reason']}={call['outcome']}"
            f"({call['elapsed_ms']}ms,{cost},{server}{details})")


class PageTimer:
    def __init__(self, number: int, *, gateway_wait_ms: int = 0, worker_wait_ms: int = 0):
        self.number = number
        self.gateway_wait_ms = gateway_wait_ms
        self.worker_wait_ms = worker_wait_ms
        self.started = time.monotonic()
        self.processing_started: float | None = None
        self.metadata: dict[str, Any] = {}

    def __enter__(self):
        return self

    def start_processing(self):
        self.processing_started = time.monotonic()

    def __exit__(self, exc_type, exc, tb):
        end = time.monotonic()
        processing_start = self.processing_started if self.processing_started is not None else end
        worker_wait_ms = self.worker_wait_ms + round((processing_start - self.started) * 1000)
        processing_ms = round((end - processing_start) * 1000)
        elapsed_ms = self.gateway_wait_ms + worker_wait_ms + processing_ms
        meta = self.metadata
        meta.update(gateway_wait_ms=self.gateway_wait_ms, worker_wait_ms=worker_wait_ms,
                    processing_ms=processing_ms, elapsed_ms=elapsed_ms)
        outcome = "ok"
        if isinstance(exc, asyncio.CancelledError):
            outcome = "cancelled"
        elif getattr(exc, "status_code", None) == 409:
            outcome = "source_lost"
        elif exc is not None:
            outcome = getattr(exc, "error_code", exc_type.__name__)
        elif meta.get("blank"):
            outcome = "blank"
        elif meta.get("decorative"):
            outcome = "decorative"
        pixels = meta.get("page_pixels") if meta.get("blank") is False else None
        view_size = f"{pixels[0]}x{pixels[1]}" if pixels else "-"
        calls = " ".join(call_summary(call) for call in meta.get("calls", []))
        report = meta.pop("_debug_report", None)
        LOGGER.info(
            "PDF page %d/%s outcome=%s warnings=%d elapsed_ms=%d gateway_wait_ms=%d worker_wait_ms=%d "
            "processing_ms=%d render_ms=%s views=%s text_hint_format=%s text_hint_chars=%d "
            "web_links=%d revision=%s calls=%s%s",
            self.number, meta.get("page_count", "?"), outcome, len(meta.get("warnings") or []),
            elapsed_ms, self.gateway_wait_ms, worker_wait_ms, processing_ms, meta.get("render_ms", "?"),
            view_size, meta.get("text_hint_format", "-"), meta.get("text_hint_chars", 0),
            meta.get("web_links", 0), READER_REVISION, calls or "-",
            f" debug={report}" if report else "",
        )

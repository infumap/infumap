# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""One page summary from the parent, including when the worker is killed."""

from __future__ import annotations

import asyncio
import logging
import time
from typing import Any

LOGGER = logging.getLogger("uvicorn.error")


def call_summary(call: dict) -> str:
    # Never log a prompt, a model reply, or text from a validation error.
    cost = f"{call.get('prompt_tokens', '?')}/{call.get('completion_tokens', '?')}tok"
    server = f"{call.get('prompt_ms', '?')}/{call.get('predicted_ms', '?')}ms"
    probe = f",probe={call['token_probe_ms']}ms" if "token_probe_ms" in call else ""
    return f"{call['attempt']}:{call['reason']}={call['outcome']}({call['elapsed_ms']}ms,{cost},{server}{probe})"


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
        views = ",".join(f"{v['width']}x{v['height']}" for v in meta.get("views", []))
        calls = " ".join(call_summary(call) for call in meta.get("calls", []))
        LOGGER.info(
            "PDF page %d/%s outcome=%s warnings=%d elapsed_ms=%d gateway_wait_ms=%d worker_wait_ms=%d "
            "processing_ms=%d render_ms=%s views=%s calls=%s",
            self.number, meta.get("page_count", "?"), outcome, len(meta.get("warnings") or []),
            elapsed_ms, self.gateway_wait_ms, worker_wait_ms, processing_ms, meta.get("render_ms", "?"),
            views or "-", calls or "-",
        )

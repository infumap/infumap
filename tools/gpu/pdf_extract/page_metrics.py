# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""One page summary from the parent, including when the worker is killed."""

from __future__ import annotations

import asyncio
import logging
import time
from collections import Counter
from typing import Any

from page_review import Inspection

LOGGER = logging.getLogger("uvicorn.error")


def record_inspection(
    call: dict, inspection: Inspection, *, action: str, original: Inspection | None = None,
) -> None:
    # Only counts cross the worker boundary. Evidence can contain document
    # text, draft warnings and error messages.
    counts = Counter(c.kind for c in inspection.concerns)
    summary = f"risks={counts['risk']},discrepancies={counts['discrepancy']},failures={counts['failure']}"
    if original is not None:
        remaining = len(inspection.remaining_from(original))
        summary += f",remaining={remaining},new={len(inspection.concerns) - remaining}"
    call["_inspection"] = f"{summary},action={action}"


def record_coverage(call: dict, inspection: Inspection, original: Inspection | None = None) -> None:
    # Separate the proposed whole-page checks from the active v4 decision.
    counts = Counter(c.reason for c in inspection.concerns)
    if original is not None:
        counts["remaining"] = len(inspection.remaining_from(original))
    summary = ",".join(f"{key}={counts[key]}" for key in sorted(counts))
    call["_inspection"] += f",coverage=[{summary}]"


def record_failed_inspection(calls: list[dict], exc: Exception) -> None:
    # A timeout before the next call starts must not overwrite the draft.
    if calls and "_inspection" not in calls[-1]:
        record_inspection(calls[-1], Inspection.failed(exc), action="reject")


def call_summary(call: dict, inspection: str) -> str:
    # Never log a prompt, a model reply, or text from a validation error.
    cost = f"{call.get('prompt_tokens', '?')}/{call.get('completion_tokens', '?')}tok"
    server = f"{call.get('prompt_ms', '?')}/{call.get('predicted_ms', '?')}ms"
    probe = f",probe={call['token_probe_ms']}ms" if "token_probe_ms" in call else ""
    details = f",{inspection}" if inspection else ""
    return f"{call['attempt']}:{call['reason']}={call['outcome']}({call['elapsed_ms']}ms,{cost},{server}{probe}{details})"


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
        # Consume private worker diagnostics before the parent returns metadata.calls.
        calls = " ".join(call_summary(call, call.pop("_inspection", "")) for call in meta.get("calls", []))
        LOGGER.info(
            "PDF page %d/%s outcome=%s warnings=%d elapsed_ms=%d gateway_wait_ms=%d worker_wait_ms=%d "
            "processing_ms=%d render_ms=%s views=%s calls=%s",
            self.number, meta.get("page_count", "?"), outcome, len(meta.get("warnings") or []),
            elapsed_ms, self.gateway_wait_ms, worker_wait_ms, processing_ms, meta.get("render_ms", "?"),
            views or "-", calls or "-",
        )

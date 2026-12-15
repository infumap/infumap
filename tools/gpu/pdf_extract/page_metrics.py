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
    figure_blocker: str | None = None,
) -> None:
    # Only counts and fixed reason codes go in the log. Evidence can contain document
    # text, draft warnings and error messages.
    counts = Counter(c.kind for c in inspection.concerns)
    summary = f"risks={counts['risk']},discrepancies={counts['discrepancy']},failures={counts['failure']}"
    if inspection.masked_photos:
        summary += f",photo_masks={inspection.masked_photos}"
    if figure_blocker:
        summary += f",figure_blocker={figure_blocker}"
    if original is not None:
        remaining = len(inspection.remaining_from(original))
        summary += f",remaining={remaining},new={len(inspection.concerns) - remaining}"
    reasons = Counter(c.reason for c in inspection.concerns)
    coverage = ",".join(f"{key}={reasons[key]}" for key in sorted(reasons))
    call["_inspection"] = f"{summary},action={action},coverage=[{coverage}]"


def record_failed_inspection(calls: list[dict], exc: Exception) -> None:
    # A timeout before the next call starts must not overwrite the draft.
    if calls and "_inspection" not in calls[-1]:
        record_inspection(calls[-1], Inspection.failed(exc), action="reject")


def call_summary(call: dict, inspection: str) -> str:
    # Never log a prompt, a model reply, or text from a validation error.
    cost = f"{call.get('prompt_tokens', '?')}/{call.get('completion_tokens', '?')}tok"
    server = f"{call.get('prompt_ms', '?')}/{call.get('predicted_ms', '?')}ms"
    probe = f",probe={call['token_probe_ms']}ms" if "token_probe_ms" in call else ""
    review = "".join(f",{key}={call[key]}" for key in ("markdown_chars", "review", "validation") if key in call)
    details = f",{inspection}" if inspection else ""
    return (f"{call['attempt']}:{call['reason']}={call['outcome']}"
            f"({call['elapsed_ms']}ms,{cost},{server}{probe}{review}{details})")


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
        report = meta.pop("_debug_report", None)
        native = meta.get("native_comparison", {})
        comparison = " ".join(f"{key}={native[key]}" for key in (
            "elapsed_ms", "pdfium_words", "docling_words", "agreed", "different", "replaced",
            "added", "conflicts", "invisible", "exit_code",
        ) if key in native)
        LOGGER.info(
            "PDF page %d/%s outcome=%s warnings=%d elapsed_ms=%d gateway_wait_ms=%d worker_wait_ms=%d "
            "processing_ms=%d render_ms=%s views=%s reviewer=%s numeric_joins=%d web_links=%d "
            "docling_parse=%s[%s] calls=%s%s",
            self.number, meta.get("page_count", "?"), outcome, len(meta.get("warnings") or []),
            elapsed_ms, self.gateway_wait_ms, worker_wait_ms, processing_ms, meta.get("render_ms", "?"),
            views or "-", meta.get("review_policy", "-"), meta.get("numeric_joins", 0),
            meta.get("web_links", 0), native.get("status", "skipped"), comparison, calls or "-",
            f" debug={report}" if report else "",
        )

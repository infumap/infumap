# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Content-free review measurements and parent timings, including killed workers."""

from __future__ import annotations

import asyncio
import logging
import time
from collections import Counter
from typing import Any

from page_markdown import source_text
from page_review import Concern, Inspection, Review

LOGGER = logging.getLogger("uvicorn.error")
# The prompt and checkpoint identity are shared with the dual-parser baseline.
# Identify this reading policy separately for offline comparisons.
REVIEW_REVISION = "visual_review_10"


def markdown_change(draft: str | None, candidate: str | None) -> str:
    if draft is None or candidate is None:
        return "unavailable"
    if draft == candidate:
        return "unchanged"
    if source_text(draft) == source_text(candidate):
        return "commentary_only"
    return "substantive"


def concern_counts(concerns: Counter[Concern]) -> dict[str, int]:
    counts = Counter()
    for concern, count in concerns.items():
        counts[concern.reason] += count
    return dict(counts)


def review_summary(
    metadata: dict, original: Inspection | None, final: Inspection | None, checked: tuple[Concern, ...],
    plan: Review | None, decision: dict, draft: str | None, candidate: str | None, worker_ms: int,
    fallback: str | None,
) -> dict:
    action, reasons = "unavailable", []
    if metadata.get("blank"):
        action, reasons = "blank", ["uniform_blank"]
    elif plan:
        action, reasons = plan.kind, plan.reasons
    elif original is not None:
        action = "accept"
        reasons = ["no_actionable_concerns" if original.concerns else "no_concerns"]
        if original.masked_photos:
            reasons.append("decorative_photo_masked")

    if not metadata.get("complete"):
        outcome = "failed"
    elif action == "repair":
        if fallback:
            outcome = "retained_draft" if draft == candidate else "partial_correction"
        else:
            outcome = "confirmed" if draft == candidate else "corrected"
    else:
        outcome = {"accept": "accepted_draft", "reread": "reread", "blank": "blank"}[action]

    reviews = metadata["calls"][1:]
    summary = {
        "revision": REVIEW_REVISION, "worker_ms": worker_ms,
        "parser_status": metadata.get("native_comparison", {}).get("status", "skipped"),
        "action": action, "reasons": reasons, "decision": outcome, "fallback": fallback,
        "requested_crop": plan.box if plan else None, "crop": decision.get("crop"),
        "change": markdown_change(draft, candidate), "review_calls": len(reviews),
    }
    for key in ("prompt_tokens", "completion_tokens", "elapsed_ms"):
        # An interrupted call with unknown usage must not look like a free call.
        summary[f"review_{key}"] = sum(c[key] for c in reviews) if all(key in c for c in reviews) else None
    if original is not None:
        before = Counter(original.concerns)
        summary["draft_concerns"] = concern_counts(before)
        summary["masked_photos"] = original.masked_photos
        if final is not None:
            after = Counter(final.concerns)
            # A reviewer can confirm a printed value even when the parser
            # still disagrees. Keep these separate from vanished signals.
            shared = before & after
            confirmed = shared & Counter(checked)
            summary.update(resolved=concern_counts(before - after), checked=concern_counts(confirmed),
                           remaining=concern_counts(shared - confirmed), new=concern_counts(after - before))
    return summary


def review_log(review: dict) -> str:
    def cost(key: str) -> str:
        value = review[f"review_{key}"]
        return str(value) if value is not None else "?"

    line = (
        f" selected={review['action']} reasons={','.join(review['reasons']) or '-'}"
        f" decision={review['decision']} fallback={review['fallback'] or '-'}"
        f" crop={review['crop'] or '-'} change={review['change']}"
        f" review_tokens={cost('prompt_tokens')}/{cost('completion_tokens')} review_ms={cost('elapsed_ms')}"
    )
    if "resolved" in review:
        line += f" resolved={sum(review['resolved'].values())} checked={sum(review['checked'].values())}"
    return line


def record_inspection(
    call: dict, inspection: Inspection, *, action: str, original: Inspection | None = None,
) -> None:
    # Only counts and fixed reason codes go in the log. Evidence can contain document
    # text, draft warnings and error messages.
    counts = Counter(c.kind for c in inspection.concerns)
    summary = f"risks={counts['risk']},discrepancies={counts['discrepancy']},failures={counts['failure']}"
    if inspection.masked_photos:
        summary += f",photo_masks={inspection.masked_photos}"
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
    thinking = (f",effort={call.get('reasoning_effort', '?')},reasoning_tokens={call.get('reasoning_tokens', '?')}"
                f"({call.get('reasoning_token_source', 'unavailable')})")
    review = "".join(f",{key}={call[key]}" for key in ("markdown_chars", "review", "validation") if key in call)
    details = f",{inspection}" if inspection else ""
    return (f"{call['attempt']}:{call['reason']}={call['outcome']}"
            f"({call['elapsed_ms']}ms,{cost},{server}{probe}{thinking}{review}{details})")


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
        decision = meta.pop("_review_log", "")
        native = meta.get("native_comparison", {})
        comparison = " ".join(f"{key}={native[key]}" for key in (
            "elapsed_ms", "pdfium_words", "docling_words", "agreed", "different", "replaced",
            "added", "conflicts", "invisible", "exit_code",
        ) if key in native)
        LOGGER.info(
            "PDF page %d/%s outcome=%s warnings=%d elapsed_ms=%d gateway_wait_ms=%d worker_wait_ms=%d "
            "processing_ms=%d render_ms=%s views=%s reviewer=%s numeric_joins=%d web_links=%d "
            "docling_parse=%s[%s] revision=%s%s calls=%s%s",
            self.number, meta.get("page_count", "?"), outcome, len(meta.get("warnings") or []),
            elapsed_ms, self.gateway_wait_ms, worker_wait_ms, processing_ms, meta.get("render_ms", "?"),
            views or "-", meta.get("review_policy", "-"), meta.get("numeric_joins", 0),
            meta.get("web_links", 0), native.get("status", "skipped"), comparison, REVIEW_REVISION, decision, calls or "-",
            f" debug={report}" if report else "",
        )

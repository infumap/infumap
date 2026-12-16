# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Opt-in diagnostics kept on the GPU host, outside page results and HTTP logs."""

from __future__ import annotations

import hashlib
import json
import os
import tempfile
from collections import Counter
from dataclasses import asdict
from pathlib import Path

from page_edits import Recovery
from page_layout import Layout
from page_metrics import review_log, review_summary
from page_review import Concern, Inspection, Review

DEBUG_DIR = "PDF_RECONSTRUCT_DEBUG_DIR"
DEBUG_ALL = "PDF_RECONSTRUCT_DEBUG_ALL"
TEXT_LIMIT = 128_000
REPORT_LIMIT = 4 * 1024 * 1024
REPLAY_VERSION = 1


def capture_all() -> bool:
    return os.environ.get(DEBUG_ALL, "").strip() == "1"


class PageDebug:
    def __init__(self):
        self.directory = os.environ.get(DEBUG_DIR, "").strip()
        self.replies = {}
        self.truncated = []
        self.model = None
        self.layout: Layout | None = None
        self.validation_warning_count = 0
        self.plan: Review | None = None
        self.decision = {}
        self.original: Inspection | None = None
        self.final: Inspection | None = None
        self.checked: tuple[Concern, ...] = ()
        self.recovery = Recovery()
        self.failure_code: str | None = None
        self.draft: str | None = None
        self.candidate: str | None = None
        self.accepted: str | None = None

    def reply(self, purpose: str, content: str) -> None:
        if self.directory:
            # Only parsed final answers belong here. Malformed or truncated
            # output can contain unmarked reasoning on some servers.
            self.replies[purpose] = self.clip(purpose, content)

    def clip(self, field: str, value: str | None) -> str | None:
        if value is None:
            return None
        if len(value) > TEXT_LIMIT:
            self.truncated.append(field)
        return value[:TEXT_LIMIT]

    def inspections(self) -> dict:
        if self.original is None:
            return {}
        samples = {"draft": [issue.prompt(i) for i, issue in enumerate(self.original.issues, 1)]}
        if self.final is None:
            return samples
        issues = [issue.primary for issue in self.final.issues]
        # A newly lost passage can be well beyond the prompt's issue cap.
        new = Counter(self.final.concerns) - Counter(self.original.concerns)
        issues = list(dict.fromkeys([c for c in new if c.kind != "risk"] + issues))[:32]
        samples["final"] = [
            {"reason": c.reason, "points": c.points[:4], "text": c.text[:240], "value": c.value[:60]}
            for c in issues
        ]
        return samples

    def finish(self, source: bytes, metadata: dict, failure: str | None, worker_ms: int) -> None:
        # Derive diagnostics after extraction, even on rejection. Neither
        # inspection formatting nor the filesystem should affect the result.
        try:
            summary = review_summary(metadata, self.original, self.final, self.checked, self.plan,
                                     self.decision, self.draft, self.candidate, worker_ms, self.recovery.fallback)
            metadata["_review_log"] = review_log(summary)
            if self.directory and (capture_all() or failure or self.recovery.fallback or metadata.get("warnings")):
                metadata["_debug_report"] = self.save(source, metadata, failure, summary)
        except Exception as exc:
            metadata["_debug_report"] = f"write_failed_{type(exc).__name__}"

    def save(self, source: bytes, metadata: dict, failure: str | None, summary: dict) -> str:
        directory = Path(self.directory).expanduser()
        directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        digest = hashlib.sha256(source).hexdigest()[:12]
        prefix = f"{digest}-page-{metadata['page_number']:04d}-"
        # Compare before link restoration. Save the actual accepted text too
        # so a patch reply never has to be applied again to inspect the page.
        markdown = {"draft": self.clip("draft", self.draft), "accepted": self.clip("accepted", self.accepted)}
        if self.recovery.proposed is not None:
            markdown["proposed"] = self.clip("proposed", self.recovery.proposed)
        if self.candidate != self.accepted:
            markdown["candidate"] = self.clip("candidate", self.candidate)
        if failure is not None:
            last = metadata["calls"][-1] if metadata["calls"] else {}
            summary["failure_code"] = last.get("validation") or self.failure_code
        report = {
            "failure": self.clip("failure", failure), "model": self.model,
            "metadata": {k: v for k, v in metadata.items() if k != "_review_log"},
            "summary": summary, "markdown": markdown, "inspections": self.inspections(),
            "replies": self.replies, "truncated": self.truncated,
        }
        if self.recovery.edits or self.recovery.fallback or self.recovery.warnings:
            report["recovery"] = self.recovery.report()
        if self.layout is not None:
            # Only private reports may contain the embedded text. Inspection
            # samples alone omit the spans that matched the original reading.
            report["replay"] = {
                "version": REPLAY_VERSION, "layout": asdict(self.layout),
                "warning_count": self.validation_warning_count,
            }
        # Bound encoded bytes too, including escaping and private metadata.
        encoded = json.dumps(report, indent=2, ensure_ascii=False).encode("utf-8", "backslashreplace")
        for key in (None, "replay", "replies"):
            if len(encoded) <= REPORT_LIMIT:
                break
            if key and key in report:
                report.pop(key)
                self.truncated.append(key)
            encoded = json.dumps(report, ensure_ascii=False).encode("utf-8", "backslashreplace")
        if len(encoded) > REPORT_LIMIT:
            raise ValueError("Debug report exceeds size limit")
        # Publish only complete files. NamedTemporaryFile creates owner-only
        # files and gives concurrent requests and retries distinct names.
        handle = tempfile.NamedTemporaryFile(prefix=prefix, dir=directory, delete=False)
        path = Path(handle.name)
        try:
            with handle:
                handle.write(encoded)
            destination = path.with_name(path.name + ".json")
            path.rename(destination)
            return destination.name
        except Exception:
            path.unlink(missing_ok=True)
            raise

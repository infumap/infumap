# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Opt-in diagnostics kept on the GPU host, outside page results and HTTP logs."""

from __future__ import annotations

import hashlib
import json
import os
import tempfile
from pathlib import Path

from page_metrics import READER_REVISION

DEBUG_DIR = "PDF_RECONSTRUCT_DEBUG_DIR"
DEBUG_ALL = "PDF_RECONSTRUCT_DEBUG_ALL"
TEXT_LIMIT = 128_000
REPORT_LIMIT = 4 * 1024 * 1024
REPLAY_VERSION = 2


def capture_all() -> bool:
    return os.environ.get(DEBUG_ALL, "").strip() == "1"


class PageDebug:
    def __init__(self):
        self.directory = os.environ.get(DEBUG_DIR, "").strip()
        self.replies = {}
        self.truncated = []
        self.model = None
        self.reading: str | None = None
        self.warning_count = 0
        self.accepted: str | None = None
        self.failure_code: str | None = None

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

    def finish(self, source: bytes, metadata: dict, failure: str | None, worker_ms: int) -> None:
        if not self.directory or not (
            capture_all() or failure or metadata.get("warnings") or len(metadata["calls"]) > 1
        ):
            return
        # A diagnostic write must never change the result of extraction.
        try:
            metadata["_debug_report"] = self.save(source, metadata, failure, worker_ms)
        except Exception as exc:
            metadata["_debug_report"] = f"write_failed_{type(exc).__name__}"

    def save(self, source: bytes, metadata: dict, failure: str | None, worker_ms: int) -> str:
        directory = Path(self.directory).expanduser()
        directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        digest = hashlib.sha256(source).hexdigest()[:12]
        prefix = f"{digest}-page-{metadata['page_number']:04d}-"
        calls = metadata["calls"]
        last = calls[-1] if calls else {}
        report = {
            "replay_version": REPLAY_VERSION, "revision": READER_REVISION, "worker_ms": worker_ms,
            "failure": self.clip("failure", failure), "model": self.model,
            "failure_code": last.get("validation") or self.failure_code if failure else None,
            "metadata": metadata, "replies": self.replies, "truncated": self.truncated,
            "warning_count": self.warning_count, "accepted": self.clip("accepted", self.accepted),
        }
        # Replay checks the model response before PDF annotation links are restored.
        if self.reading != self.accepted:
            report["reading"] = self.clip("reading", self.reading)
        encoded = json.dumps(report, indent=2, ensure_ascii=False).encode("utf-8", "backslashreplace")
        if len(encoded) > REPORT_LIMIT:
            report.pop("replies")
            self.truncated.append("replies")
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

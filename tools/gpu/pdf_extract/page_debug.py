# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Opt-in diagnostics kept on the GPU host, outside page results and HTTP logs."""

from __future__ import annotations

import hashlib
import json
import os
import tempfile
from collections import Counter
from pathlib import Path

from page_review import Inspection

DEBUG_DIR = "PDF_RECONSTRUCT_DEBUG_DIR"


class PageDebug:
    def __init__(self):
        self.directory = os.environ.get(DEBUG_DIR, "").strip()
        self.replies = {}
        self.inspections = {}
        self.model = None

    def reply(self, purpose: str, content: str) -> None:
        if self.directory:
            # Capture malformed JSON too. Never store the images, messages,
            # hidden reasoning field or the HTTP request/response envelope.
            self.replies[purpose] = content[:128_000]

    def inspect(self, stage: str, inspection: Inspection, original: Inspection | None = None) -> None:
        if not self.directory:
            return
        if original is None:
            self.inspections[stage] = [issue.prompt(i) for i, issue in enumerate(inspection.issues, 1)]
            return
        issues = [issue.primary for issue in inspection.issues]
        # A newly lost passage can be well beyond the prompt's issue cap.
        new = Counter(inspection.concerns) - Counter(original.concerns)
        issues = list(dict.fromkeys([c for c in new if c.kind != "risk"] + issues))[:32]
        self.inspections[stage] = [
            {"reason": c.reason, "points": c.points[:4], "text": c.text[:240], "value": c.value[:60]}
            for c in issues
        ]

    def save(self, source: bytes, metadata: dict, failure: str | None) -> str | None:
        if not self.directory or not (failure or metadata.get("warnings")):
            return None
        try:
            directory = Path(self.directory).expanduser()
            directory.mkdir(mode=0o700, parents=True, exist_ok=True)
            digest = hashlib.sha256(source).hexdigest()[:12]
            prefix = f"{digest}-page-{metadata['page_number']:04d}-"
            report = {"failure": failure, "model": self.model, "metadata": metadata,
                      "inspections": self.inspections, "replies": self.replies}
            # Unique names prevent parallel requests or retries overwriting
            # one another. NamedTemporaryFile creates owner-only files.
            with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", prefix=prefix, suffix=".json",
                                             dir=directory, delete=False) as handle:
                json.dump(report, handle, indent=2, ensure_ascii=False)
                return Path(handle.name).name
        except (OSError, ValueError, TypeError, RuntimeError) as exc:
            # A full disk or unwritable directory must not change page success.
            return f"write_failed_{type(exc).__name__}"

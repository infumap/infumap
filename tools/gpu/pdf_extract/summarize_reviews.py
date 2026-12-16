# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Summarize one PDF's private worker reports without printing document text."""

from __future__ import annotations

import argparse
import json
import re
from collections import Counter
from pathlib import Path


def reasoning_count(call: dict) -> str:
    count = call.get("reasoning_tokens")
    source = call.get("reasoning_token_source")
    if type(count) is int and count >= 0:
        return f"~{count}" if source == "estimated" else str(count)
    return "seen" if source == "observed" else "?"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="Private report directory for one run")
    parser.add_argument("prefix", nargs="?", help="First 12 hex digits from the debug filename")
    args = parser.parse_args()
    if args.prefix is None:
        prefixes = {p.name[:12] for p in args.directory.glob("????????????-page-*.json")}
        if not prefixes:
            parser.error("No PDF reports found")
        if len(prefixes) > 1:
            parser.error("Multiple PDFs found. Specify the 12-digit prefix of one PDF.")
        args.prefix = prefixes.pop()
    if not re.fullmatch(r"[0-9a-f]{12}", args.prefix):
        parser.error("Expected the 12 lowercase hex digits before -page-")
    files = sorted(args.directory.glob(f"{args.prefix}-page-*.json"))
    if not files:
        parser.error("No matching reports")

    seen = Counter()
    accepted = set()
    failures = Counter()
    models, revisions, page_counts = set(), set(), set()
    calls = retries = worker_ms = clipped = 0
    print("page result warnings parser calls reasoning_by_call worker_ms retry_reason")
    for position, path in enumerate(files, 1):
        try:
            report = json.loads(path.read_bytes())
            meta = report["metadata"]
            number = meta["page_number"]
            seen[number] += 1
            if "page_count" in meta:
                page_counts.add(meta["page_count"])
            if report.get("model"):
                models.add(report["model"])
            revisions.add(report["revision"])
            if meta.get("complete") and report["failure"] is None:
                accepted.add(number)
                result = "blank" if meta["blank"] else "decorative" if meta["decorative"] else "ok"
            else:
                result = report["failure_code"] or "failed"
                failures[result] += 1
            attempts = meta["calls"]
            calls += len(attempts)
            retries += len(attempts) > 1
            worker_ms += report["worker_ms"]
            clipped += bool(report["truncated"])
            reasoning = "/".join(reasoning_count(call) for call in attempts) or "-"
            print(number, result, len(meta["warnings"]), meta.get("native_comparison", {}).get("status", "-"),
                  len(attempts), reasoning, report["worker_ms"],
                  attempts[0].get("validation", "-") if len(attempts) > 1 else "-")
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            parser.error(f"Unreadable or unsupported report at position {position}. Check the run directory.")

    if len(models) > 1 or len(revisions) > 1 or len(page_counts) > 1:
        parser.error("Mixed runs. Use a fresh directory for each model and revision.")
    count = next(iter(page_counts), None)
    print(f"revision={revisions.pop()} reports={len(files)} pages={len(seen)}/{count or '?'} "
          f"usable={len(accepted)} clipped={clipped}")
    if len(seen) != count:
        print("Incomplete coverage. Totals describe captured reports only.")
    if len(seen) != len(files):
        print("Repeated pages. Costs include every attempt. Each usable page counts once.")
    print(f"calls={calls} rereads={retries} calls_per_page={calls / len(seen):.2f}")
    if failures:
        print("Failures", dict(failures))
    print("worker_ms_per_usable_page=", round(worker_ms / len(accepted)) if accepted else "?", sep="")


if __name__ == "__main__":
    main()

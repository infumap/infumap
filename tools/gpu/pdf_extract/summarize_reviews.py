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
    changes = Counter()
    decisions = Counter()
    failures = Counter()
    models, revisions, page_counts = set(), set(), set()
    calls = blind = third = worker_ms = truncated = 0
    totals = {"review_prompt_tokens": 0, "review_completion_tokens": 0, "review_elapsed_ms": 0}
    print("page result failure_code warnings parser action decision fallback change calls reasoning_by_call "
          "review_in/out worker_ms reasons")
    for position, path in enumerate(files, 1):
        try:
            report = json.loads(path.read_bytes())
            meta, summary = report["metadata"], report["summary"]
            number = meta["page_number"]
            seen[number] += 1
            if "page_count" in meta:
                page_counts.add(meta["page_count"])
            if report.get("model"):
                models.add(report["model"])
            revisions.add(summary["revision"])
            ok = meta.get("complete") and report["failure"] is None
            if ok:
                accepted.add(number)
                changes[summary["change"]] += 1
            truncated += bool(report.get("truncated"))
            purposes = [call["reason"] for call in meta["calls"]]
            reasoning = "/".join(reasoning_count(call) for call in meta["calls"]) or "-"
            calls += len(purposes)
            blind += "figures" in purposes
            third += "reconcile" in purposes
            worker_ms += summary["worker_ms"]
            for key, total in totals.items():
                value = summary[key]
                totals[key] = None if total is None or value is None else total + value
            tokens = "/".join(str(summary[k]) if summary[k] is not None else "?" for k in
                              ("review_prompt_tokens", "review_completion_tokens"))
            # A failed transcription may have recovered on a reread. Only
            # the last call can supply the terminal validation code.
            failure_code = "-"
            if not ok:
                last = meta["calls"][-1] if meta["calls"] else {}
                failure_code = summary.get("failure_code") or last.get("validation") or "?"
                failures[failure_code] += 1
            decision = summary.get("decision", "-")
            if decision != "-":
                decisions[decision] += 1
            print(number, "ok" if ok else "failed", failure_code, len(meta["warnings"]), summary["parser_status"],
                  summary["action"], decision, summary.get("fallback") or "-", summary["change"],
                  len(purposes), reasoning, tokens, summary["worker_ms"],
                  ",".join(summary["reasons"]) or "-")
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            parser.error(f"Unreadable or unsupported report at position {position}. Check the run directory.")

    if len(models) > 1 or len(revisions) > 1 or len(page_counts) > 1:
        parser.error("Mixed runs. Use a fresh directory for each model and revision.")
    count = next(iter(page_counts), None)
    print(f"revision={revisions.pop()} reports={len(files)} pages={len(seen)}/{count or '?'} "
          f"usable={len(accepted)} truncated={truncated}")
    if len(seen) != count:
        print("Incomplete coverage. Totals describe captured reports only.")
    if len(seen) != len(files):
        print("Repeated pages. Costs include every attempt. Each usable page counts once.")
    historical = f" blind={blind} third_calls={third}" if blind or third else ""
    print(f"calls={calls} calls_per_page={calls / len(seen):.2f}{historical}")
    if decisions:
        print("Decisions", dict(decisions))
    if failures:
        print("Failures", dict(failures))
    print(" ".join(f"{key}={value if value is not None else '?'}" for key, value in totals.items()))
    print("worker_ms_per_usable_page=", round(worker_ms / len(accepted)) if accepted else "?", sep="")
    print("Accepted readings by change", dict(changes))


if __name__ == "__main__":
    main()

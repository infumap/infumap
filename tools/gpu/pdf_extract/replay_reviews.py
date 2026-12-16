# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Compare the current PDF validator with saved readings, without a PDF or model."""

from __future__ import annotations

import argparse
import json
import re
from collections import Counter
from pathlib import Path

from pydantic import TypeAdapter

from page_debug import REPORT_LIMIT, REPLAY_VERSION, PageDebug
from page_layout import Box, Layout
from page_metrics import REVIEW_REVISION, review_summary
from page_quality import IncompletePage, parse_reply
from page_vision import evaluate_page


LAYOUT = TypeAdapter(Layout)


class NeedsModel(Exception):
    """No recorded response answers the question the validator now asks."""


class Unavailable(Exception):
    """The report lacks evidence needed for a reliable comparison."""


def replay(report: dict) -> tuple[dict, list[str] | None, str | None]:
    evidence = report.get("replay")
    if report.get("truncated"):
        raise Unavailable("clipped_report")
    if not evidence or evidence.get("version") != REPLAY_VERSION:
        raise Unavailable("missing_or_unsupported_evidence")
    # Restore immutable tuples, including point pairs used as Counter keys.
    layout = LAYOUT.validate_json(json.dumps(evidence["layout"]), strict=True)
    recorded = report["metadata"]["calls"]
    previous = report["summary"]
    debug = PageDebug()
    calls = []

    def read(reason: str, context: str, box: Box | None) -> tuple[dict, dict]:
        index = len(calls)
        if index and previous["action"] != reason:
            raise NeedsModel("different_action")
        if index >= len(recorded) or recorded[index]["reason"] != reason:
            raise Unavailable("missing_call")
        if reason == "repair":
            # An identical issue number can refer to a completely different
            # passage after a validator change. Never apply stale evidence.
            if (list(box) if box else None) != previous["requested_crop"]:
                raise NeedsModel("different_crop")
            original = {"issues": report["inspections"]["draft"], "draft": report["markdown"]["draft"]}
            if json.loads(context) != original:
                raise NeedsModel("different_review_context")
            debug.decision["crop"] = previous["crop"]
        call = recorded[index].copy()
        calls.append(call)
        # Invalid generations are recorded as codes. Their partial output
        # could contain reasoning and must never be saved or reconstructed.
        if call["outcome"] == "IncompletePage":
            raise IncompletePage("Recorded generation failure.", call["validation"])
        if call["outcome"] not in ("ok", "partial", "invalid", "validation_failed"):
            raise Unavailable("service_error")
        reply = report["replies"].get(reason)
        if not isinstance(reply, str):
            raise Unavailable("missing_reply")
        try:
            return parse_reply(reply), {}
        except IncompletePage as exc:
            # The worker only saves parsed replies. A damaged report is
            # not evidence that the model generated a bad answer.
            raise Unavailable("invalid_saved_reply") from exc

    failure = missing = None
    warnings = None
    try:
        _, diagnostics = evaluate_page(layout, calls, debug, read)
        warnings = diagnostics["warnings"]
    except IncompletePage as exc:
        failure = exc.code
    except NeedsModel as exc:
        missing = str(exc)

    summary = review_summary(
        {"calls": calls, "complete": warnings is not None}, debug.original, debug.final, debug.checked,
        debug.plan, debug.decision, debug.draft, debug.candidate, 0, debug.recovery.fallback,
    )
    summary["failure_code"] = failure
    if missing:
        summary["decision"] = "needs_model"
        summary["detail"] = missing
    return summary, warnings, debug.candidate


def compare(report: dict) -> tuple[str, str]:
    old = report["summary"]
    meta = report["metadata"]
    if meta.get("blank") and meta.get("complete"):
        return "blank", "no_model_call"
    new, warnings, candidate = replay(report)
    fields = []

    def diff(label: str, before, after) -> None:
        if before != after:
            fields.append(f"{label}={before}->{after}")

    diff("action", old["action"], new["action"])
    diff("reasons", ",".join(old["reasons"]), ",".join(new["reasons"]))
    before, after = old["draft_concerns"], new["draft_concerns"]
    for key in sorted(before.keys() | after.keys()):
        diff(key, before.get(key, 0), after.get(key, 0))
    if new["decision"] == "needs_model":
        return "needs_model", " ".join([*fields, new["detail"]])
    for key in ("decision", "fallback", "failure_code"):
        diff(key, old.get(key) or "-", new.get(key) or "-")
    count = report["replay"]["warning_count"]
    if count != len(warnings or []):
        diff("warnings", count, len(warnings or []))
    elif warnings is not None and warnings != meta["warnings"][:count]:
        fields.append("warnings=changed")
    if warnings is not None and meta.get("complete"):
        # The accepted copy can include links restored from PDF annotations.
        saved = report["markdown"]
        if candidate != saved.get("candidate", saved["accepted"]):
            fields.append("markdown=changed")
    return ("changed" if fields else "same"), " ".join(fields) or new["decision"]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path, help="Private report or directory of reports")
    parser.add_argument("prefix", nargs="?", help="Limit a directory to one 12-digit PDF hash prefix")
    args = parser.parse_args()
    if not (args.path.is_file() or args.path.is_dir()):
        parser.error("Expected a report file or directory")
    if args.prefix and (not args.path.is_dir() or not re.fullmatch("[0-9a-f]{12}", args.prefix)):
        parser.error("Use a directory and the 12 lowercase hex digits before -page-")
    files = (sorted(args.path.glob(f"{args.prefix or '????????????'}-page-*.json"))
             if args.path.is_dir() else [args.path])
    if not files:
        parser.error("No matching reports")
    totals = Counter()
    print(f"validator={REVIEW_REVISION} reports={len(files)}")
    print("pdf page recorded status details")
    for path in files:
        prefix = path.name[:12]
        prefix = prefix if re.fullmatch("[0-9a-f]{12}", prefix) else "-"
        page = revision = "?"
        try:
            if path.stat().st_size > REPORT_LIMIT:
                raise Unavailable("oversized_report")
            report = json.loads(path.read_bytes())
            page = int(report["metadata"]["page_number"])
            revision = report["summary"]["revision"]
            status, detail = compare(report)
        except Unavailable as exc:
            status, detail = "unavailable", str(exc)
        except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError, RecursionError):
            # Parser exceptions can contain document text.
            status, detail = "unavailable", "invalid_report"
        totals[status] += 1
        print(prefix, page, revision, status, detail)
    print(" ".join(f"{status}={totals[status]}" for status in
                   ("same", "changed", "needs_model", "unavailable", "blank")))


if __name__ == "__main__":
    main()

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Compare the current PDF validator with saved readings, without a PDF or model."""

from __future__ import annotations

import argparse
import json
import re
from collections import Counter
from pathlib import Path

from page_debug import REPORT_LIMIT, REPLAY_VERSION
from page_metrics import READER_REVISION
from page_quality import IncompletePage, Reading, parse_reply, read_with_recovery


class Unavailable(Exception):
    """The report lacks evidence needed for a reliable comparison."""


class NeedsModel(Exception):
    """Replay reached a second call that was never made."""


def compare(report: dict) -> tuple[str, str]:
    if report.get("replay_version") != REPLAY_VERSION:
        raise Unavailable("unsupported_report")
    if report.get("truncated"):
        raise Unavailable("clipped_report")
    meta = report["metadata"]
    if meta.get("blank") and meta.get("complete"):
        return "blank", "no_model_call"
    calls = meta["calls"]
    if not calls or not (meta.get("complete") or calls[-1].get("validation")):
        raise Unavailable("no_reading")
    used = []

    def read(reason: str) -> Reading:
        if len(used) == len(calls):
            raise NeedsModel
        call = calls[len(used)]
        if call["reason"] != reason:
            raise Unavailable("unexpected_call")
        used.append(reason)
        reply = report["replies"].get(reason)
        if reply is None:
            # Never reconstruct raw malformed or truncated generation text.
            if call.get("validation"):
                raise IncompletePage("Recorded generation failure.", call["validation"])
            raise Unavailable("missing_reply")
        try:
            data = parse_reply(reply)
        except IncompletePage as exc:
            raise Unavailable("invalid_saved_reply") from exc
        return Reading.parse(data)

    failure = None
    reading = None
    try:
        reading = read_with_recovery(read)
    except IncompletePage as exc:
        failure = exc.code
    except NeedsModel:
        return "needs_model", "missing_reread"

    fields = []
    if len(used) != len(calls):
        fields.append(f"calls={len(calls)}->{len(used)}")
    if failure != report["failure_code"]:
        fields.append(f"result={report['failure_code'] or 'ok'}->{failure or 'ok'}")
    if reading and meta.get("complete"):
        if reading.markdown != report.get("reading", report["accepted"]):
            fields.append("markdown=changed")
        if reading.warnings != meta["warnings"][:report["warning_count"]]:
            fields.append("warnings=changed")
    return ("changed" if fields else "same"), " ".join(fields) or failure or used[-1]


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
    print(f"validator={READER_REVISION} reports={len(files)}")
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
            revision = report["revision"]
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

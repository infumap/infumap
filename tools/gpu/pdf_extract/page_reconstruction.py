# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Run PDF reconstruction workers and validate their output."""

from __future__ import annotations

import asyncio
import json
import os
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

from extraction_errors import (
    BackendUnavailableError,
    DocumentRejectedError,
    ExtractionTimeoutError,
    PDF_CONVERSION_TIMEOUT_ERROR_CODE,
    PDF_EXTRACTION_FAILED_ERROR_CODE,
)
from page_markdown import page_section
from page_metrics import PageTimer
from page_quality import valid_body
from page_vision import EFFORT_ENV, PROMPT_VERSION, REASONING_EFFORT


async def run_worker(
    data: bytes, page: int, seconds: float, *, expected_model: str | None = None,
    reasoning_effort: str = REASONING_EFFORT,
) -> dict:
    deadline = time.monotonic() + seconds
    args = [sys.executable, str(Path(__file__).with_name("page_worker.py")), str(page), str(deadline)]
    if expected_model is not None:
        args.append(expected_model)
    # Different jobs can share this service. Override only the child environment
    # so the requested effort applies to this page and its possible reread.
    process = await asyncio.create_subprocess_exec(
        *args, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        env={**os.environ, EFFORT_ENV: reasoning_effort},
    )
    try:
        output, _ = await asyncio.wait_for(process.communicate(data), seconds)
        if process.returncode:
            raise BackendUnavailableError("PDF reconstruction worker failed.")
        return json.loads(output)
    except asyncio.TimeoutError as exc:
        raise DocumentRejectedError(PDF_CONVERSION_TIMEOUT_ERROR_CODE, f"PDF page {page} timed out.") from exc
    finally:
        if process.returncode is None:
            try:
                process.kill()
            except ProcessLookupError:
                pass
            # Drain any output already in the pipe after cancelling communicate().
            await process.communicate()


def reconstruct_page(
    file_bytes: bytes, page_number: int, *, deadline: float, worker_wait_ms: int = 0
) -> tuple[str, dict[str, Any]]:
    with PageTimer(page_number, worker_wait_ms=worker_wait_ms) as timer:
        timer.start_processing()
        # Keep PDFium and the blocking model call in one killable process. Only
        # the PDF goes in and Markdown comes back, never the enlarged bitmaps.
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ExtractionTimeoutError("PDF reconstruction deadline expired.")
        try:
            worker = subprocess.run(
                [sys.executable, str(Path(__file__).with_name("page_worker.py")), str(page_number), str(deadline)],
                input=file_bytes,
                stdout=subprocess.PIPE,
                timeout=remaining,
                check=True,
            )
            result = json.loads(worker.stdout)
        except subprocess.TimeoutExpired as exc:
            raise ExtractionTimeoutError("PDF reconstruction deadline expired.") from exc
        except (OSError, subprocess.CalledProcessError, ValueError) as exc:
            raise BackendUnavailableError(f"PDF reconstruction worker failed: {exc}") from exc
        return page_result(result, page_number, timer)


def valid_calls(metadata: dict[str, Any]) -> bool:
    calls = metadata.get("calls")
    if not isinstance(calls, list):
        return False
    if metadata.get("blank") is True:
        return not calls
    if len(calls) not in (1, 2) or not all(isinstance(call, dict) for call in calls):
        return False
    if calls[0].get("reason") != "transcription" or calls[-1].get("outcome") != "ok":
        return False
    if len(calls) == 1:
        return True

    # Only a failed transcription with a recorded reason can trigger a reread.
    outcome = calls[0].get("outcome")
    validation = calls[0].get("validation")
    return (
        calls[1].get("reason") == "reread"
        and isinstance(outcome, str) and outcome not in ("", "ok")
        and isinstance(validation, str) and bool(validation)
    )


def page_result(result: dict[str, Any], page_number: int, timer: PageTimer) -> tuple[str, dict[str, Any]]:
    if isinstance(result.get("metadata"), dict):
        timer.metadata = result["metadata"]
    if "error_code" in result:
        raise DocumentRejectedError(result["error_code"], result["message"])
    if "backend_error" in result:
        raise BackendUnavailableError(result["backend_error"])
    markdown, metadata = result.get("markdown"), result.get("metadata")
    prefix = page_section(page_number, "")
    if (
        not isinstance(markdown, str) or not markdown.startswith(prefix)
        or not isinstance(metadata, dict) or metadata.get("complete") is not True
        or type(metadata.get("page_number")) is not int or metadata["page_number"] != page_number
        or type(metadata.get("page_count")) is not int
        or not 1 <= page_number <= metadata["page_count"]
        or not isinstance(metadata.get("warnings"), list)
        or not all(isinstance(w, str) and w.strip() for w in metadata["warnings"])
        or type(metadata.get("prompt_version")) is not int or metadata["prompt_version"] != PROMPT_VERSION
    ):
        raise BackendUnavailableError(f"Invalid reconstruction worker result for page {page_number}.")
    blank, decorative = metadata.get("blank"), metadata.get("decorative")
    model = metadata.get("model")
    body = markdown[len(prefix):]
    if (
        type(blank) is not bool or type(decorative) is not bool or (blank and decorative)
        or not valid_calls(metadata)
        or (not blank and (not isinstance(model, str) or not model.strip()))
        or ((blank or decorative) and metadata["warnings"])
        or ("[unclear]" in body.casefold() and not metadata["warnings"])
        or not valid_body(body, empty=blank or decorative)
    ):
        raise DocumentRejectedError(PDF_EXTRACTION_FAILED_ERROR_CODE, f"Incomplete page {page_number}.")
    return markdown, metadata


def reconstruct_document(file_bytes: bytes, *, deadline: float) -> tuple[str, dict[str, Any]]:
    """Assemble only a complete, ordered run. Never return the successful prefix."""
    sections = []
    pages = []
    number = 1
    model = None
    while True:
        markdown, page = reconstruct_page(file_bytes, number, deadline=deadline)
        if not pages:
            count, version = page["page_count"], page["prompt_version"]
        model = model or page.get("model")
        if (
            page["page_count"] != count or page["prompt_version"] != version
            or (page.get("model") and page["model"] != model)
        ):
            raise DocumentRejectedError(PDF_EXTRACTION_FAILED_ERROR_CODE, f"Inconsistent run on page {number}.")
        sections.append(markdown)
        pages.append(page)
        if number == count:
            break
        number += 1
    return "\n\n".join(sections), {
        "backend": "pdfium_vlm", "complete": True, "page_count": count, "page_stats": pages,
        "model": model, "prompt_version": version,
        "warnings": [
            {"page_number": page["page_number"], "message": warning}
            for page in pages for warning in page["warnings"]
        ],
    }

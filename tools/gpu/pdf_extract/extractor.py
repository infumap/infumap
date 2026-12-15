# Copyright (C) The Infumap Authors
# This file is part of Infumap.
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU Affero General Public License as
# published by the Free Software Foundation, either version 3 of the
# License, or (at your option) any later version.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
# GNU Affero General Public License for more details.
#
# You should have received a copy of the GNU Affero General Public License
# along with this program.  If not, see <https://www.gnu.org/licenses/>.

from __future__ import annotations

import json
import logging
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

from docling_backend import DoclingBackend
from page_markdown import page_section
from page_metrics import PageTimer
from page_quality import valid_body
from page_vision import PROMPT_VERSION
from extraction_errors import (
    BackendUnavailableError,
    DoclingConversionError,
    DocumentRejectedError,
    ExtractionTimeoutError,
    PDF_EXTRACTION_FAILED_ERROR_CODE,
    PDF_NATIVE_TEXT_UNAVAILABLE_ERROR_CODE,
    is_resource_failure,
)

LOGGER = logging.getLogger("uvicorn.error")
# Reported with every extraction. Bump it when routing, Markdown export or a
# pinned extraction package changes, so extracted text can be traced to the
# code that produced it.
SERVICE_VERSION = "0.4.0"
# Version the stricter policy separately: existing upload extraction is unchanged.
NATIVE_ONLY_POLICY_VERSION = 1
# Share of the conversion deadline native extraction may use, leaving OCR time
# to run.
NATIVE_TIME_BUDGET_FRACTION = 0.5
# Docling conversion statuses whose OCR output is used.
USABLE_OCR_STATUSES = {"success", "partial_success"}


def extraction_info(
    backend: str,
    *,
    fallback_reason: str | None = None,
    assessment: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Describe how the returned Markdown was produced.

    This block's shape is stable for Infumap, unlike the other diagnostics.
    backend is "docling" or "docling_ocr"; service_version identifies the
    OCR engine. Page lists describe native extraction, so they are empty for
    OCR, and fallback_reason says why OCR was used.
    """
    return {
        "backend": backend,
        "service_version": SERVICE_VERSION,
        "fallback_reason": fallback_reason,
        "unusable_pages": list((assessment or {}).get("unusable_pages") or []),
        "warning_pages": list((assessment or {}).get("warning_pages") or []),
    }


def conversion_diagnostics(result: dict[str, Any]) -> dict[str, Any]:
    return {
        "version": result.get("version"),
        "status": result.get("status"),
        "errors": result.get("errors", []),
        "confidence": result.get("confidence"),
    }


class PdfExtractor:
    """Use native extraction unless the document is mostly scanned or garbled.

    Otherwise, or when native extraction fails on the document, OCR every page
    with Docling. If OCR also fails on it, the document is rejected as
    pdf_extraction_failed. BackendUnavailableError is reserved for problems
    with the service itself, which the caller retries.
    """

    def __init__(self) -> None:
        self.docling = DoclingBackend()

    def load(self) -> None:
        self.docling.load()

    def reconstruct_page(
        self, file_bytes: bytes, page_number: int, *, deadline: float, worker_wait_ms: int = 0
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
            return self.page_result(result, page_number, timer)

    @staticmethod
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
        checks = metadata.get("verification")
        model = metadata.get("model")
        body = markdown[len(prefix):]
        # Mirror the structural checks in Infumap. Only the worker has the
        # rendered page and can decide whether an omission was resolved.
        action = checks.get("action") if isinstance(checks, dict) else None
        attempts = {"blank": 0, "accept": 1, "reread": 2, "repair": 2, "figures": 2, "reconcile": 3}
        needs_reading = not blank
        if (
            type(blank) is not bool or type(decorative) is not bool or (blank and decorative)
            or not isinstance(action, str) or action not in attempts
            or type(metadata.get("attempts")) is not int or metadata["attempts"] != attempts[action]
            or checks.get("final_checked") is not True
            or checks.get("uniform_blank") is not blank or blank != (action == "blank")
            or checks.get("markdown_checked") is not needs_reading
            or checks.get("reviewed") is not (action in ("repair", "figures", "reconcile"))
            or checks.get("independent_reading") is not (action in ("figures", "reconcile"))
            or (needs_reading and (not isinstance(model, str) or not model.strip()))
            or (decorative and action not in ("accept", "reread"))
            or ((blank or decorative) and metadata["warnings"])
            or ("[unclear]" in body.casefold() and not metadata["warnings"])
            or not valid_body(body, empty=blank or decorative)
        ):
            raise DocumentRejectedError(PDF_EXTRACTION_FAILED_ERROR_CODE, f"Incomplete page {page_number}.")
        return markdown, metadata

    def reconstruct_document(self, file_bytes: bytes, *, deadline: float) -> tuple[str, dict[str, Any]]:
        """Assemble only a complete, ordered run. Never return the successful prefix."""
        sections = []
        pages = []
        number = 1
        model = None
        while True:
            markdown, page = self.reconstruct_page(file_bytes, number, deadline=deadline)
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

    def convert_native(
        self, file_bytes: bytes, file_name: str, *, deadline: float
    ) -> tuple[str, dict[str, Any]]:
        """Extract native text only, rejecting incomplete results without OCR.

        This path intentionally does not call convert(), whose upload policy
        includes OCR fallback. The worker's native pass disables OCR and
        generative enrichments and rejects OCR-derived parsed text cells.
        """
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ExtractionTimeoutError("PDF conversion deadline expired.")
        try:
            result = self.docling.convert(file_bytes, file_name, timeout_secs=remaining, ocr=False)
        except DoclingConversionError as exc:
            if time.monotonic() >= deadline:
                raise ExtractionTimeoutError("Native PDF conversion deadline expired.") from exc
            if is_resource_failure(str(exc)):
                raise BackendUnavailableError(f"Docling native extraction: {exc}") from exc
            raise DocumentRejectedError(
                PDF_NATIVE_TEXT_UNAVAILABLE_ERROR_CODE,
                f"Native PDF text extraction failed; OCR is disabled: {exc}",
            ) from exc

        assessment = result.get("assessment")
        markdown = result.get("markdown")
        # Missing quality/provenance information is a worker failure, never
        # permission to accept an unverified result or attempt OCR.
        if (
            not isinstance(assessment, dict)
            or "fallback_reason" not in assessment
            or not isinstance(assessment.get("unusable_pages"), list)
            or not isinstance(assessment.get("warning_pages"), list)
            or not isinstance(assessment.get("pages"), list)
            or not isinstance(markdown, str)
            or type(result.get("page_count")) is not int
        ):
            raise BackendUnavailableError("Docling native worker returned incomplete extraction diagnostics.")

        reason = assessment["fallback_reason"]
        if reason is None and (result.get("status") != "success" or result.get("errors")):
            reason = "native conversion did not complete successfully"
        if reason is None and assessment["unusable_pages"]:
            reason = f"unusable native-text pages: {assessment['unusable_pages']}"
        if reason is None and assessment["warning_pages"]:
            reason = f"native text coverage warnings on pages: {assessment['warning_pages']}"
        if reason is None and len(assessment["pages"]) != result["page_count"]:
            reason = "native text coverage assessment is incomplete"
        if reason is None and not markdown.strip():
            reason = "document contains no readable native text"
        if reason is not None:
            raise DocumentRejectedError(
                PDF_NATIVE_TEXT_UNAVAILABLE_ERROR_CODE,
                f"Native PDF text is unavailable or incomplete; OCR is disabled: {reason}",
            )

        LOGGER.info("Selected PDF extraction: file=%s method=native_only pages=%s", file_name, result["page_count"])
        info = extraction_info("docling", assessment=assessment)
        info.update(
            {
                "policy": "native_only",
                "policy_version": NATIVE_ONLY_POLICY_VERSION,
                "ocr_performed": False,
            }
        )
        return markdown, {
            "backend": "docling",
            "page_count": result["page_count"],
            "docling": {**conversion_diagnostics(result), "assessment": assessment},
            "extraction": info,
        }

    def convert(
        self, file_bytes: bytes, file_name: str, *, deadline: float
    ) -> tuple[str, dict[str, Any]]:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ExtractionTimeoutError("PDF conversion deadline expired.")
        try:
            result = self.docling.convert(
                file_bytes, file_name, timeout_secs=remaining * NATIVE_TIME_BUDGET_FRACTION
            )
            assessment = result.get("assessment")
            if not isinstance(assessment, dict) or "fallback_reason" not in assessment:
                raise DoclingConversionError("Docling worker returned no coverage assessment.")
            if assessment["fallback_reason"] is None and not isinstance(result.get("markdown"), str):
                raise DoclingConversionError("Accepted Docling result contains no Markdown.")
        except DoclingConversionError as exc:
            reason = f"docling_conversion_failed: {exc}"
            native = {"error": str(exc)}
            LOGGER.warning("Native extraction failed; falling back to OCR: file=%s reason=%s", file_name, exc)
        else:
            reason = assessment["fallback_reason"]
            native = {**conversion_diagnostics(result), "assessment": assessment}
            if reason is None:
                LOGGER.info(
                    "Selected PDF extraction: file=%s method=native pages=%s unusable_pages=%s warning_pages=%s",
                    file_name,
                    result["page_count"],
                    assessment.get("unusable_pages"),
                    assessment.get("warning_pages"),
                )
                return result["markdown"], {
                    "backend": "docling",
                    "page_count": result["page_count"],
                    "docling": native,
                    "extraction": extraction_info("docling", assessment=assessment),
                }

        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ExtractionTimeoutError("PDF conversion deadline expired before OCR fallback.")
        LOGGER.info("Selected PDF extraction: file=%s method=ocr fallback_reason=%s", file_name, reason)
        try:
            result = self.docling.convert(file_bytes, file_name, timeout_secs=remaining, ocr=True)
            if not isinstance(result.get("markdown"), str):
                raise DoclingConversionError("Docling OCR result contains no Markdown.")
            if result.get("status") not in USABLE_OCR_STATUSES:
                raise DoclingConversionError(f"Docling OCR conversion status was {result.get('status')!r}.")
        except DoclingConversionError as exc:
            if time.monotonic() >= deadline:
                raise ExtractionTimeoutError("PDF conversion deadline expired during OCR.") from exc
            if is_resource_failure(str(exc)):
                raise BackendUnavailableError(f"Docling OCR: {exc}") from exc
            raise DocumentRejectedError(
                PDF_EXTRACTION_FAILED_ERROR_CODE,
                f"Neither native extraction nor OCR could extract this PDF ({reason}; Docling OCR: {exc}).",
            ) from exc
        ocr = result.get("ocr") or {}
        LOGGER.info(
            "OCR completed: file=%s pages=%s status=%s engine=%s lang=%s device=%s",
            file_name,
            result.get("page_count"),
            result.get("status"),
            ocr.get("engine"),
            ocr.get("lang"),
            ocr.get("device"),
        )
        return result["markdown"], {
            "backend": "docling_ocr",
            "page_count": result.get("page_count"),
            "fallback_reason": reason,
            "docling": native,
            "ocr": {**conversion_diagnostics(result), **ocr},
            "extraction": extraction_info("docling_ocr", fallback_reason=reason),
        }

    def close(self) -> None:
        self.docling.cancel()

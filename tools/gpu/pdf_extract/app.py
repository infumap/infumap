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

import asyncio
import logging
import math
import os
import platform
import time
from contextlib import asynccontextmanager
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path
from typing import Any, Literal

from fastapi import FastAPI, HTTPException, Query, Request
from fastapi.responses import JSONResponse
from pydantic import BaseModel
from python_multipart import MultipartParser
from python_multipart.multipart import parse_options_header

from extractor import NATIVE_ONLY_POLICY_VERSION, SERVICE_VERSION, PdfExtractor
from page_debug import DEBUG_ALL, DEBUG_DIR, REPLAY_VERSION, capture_all
from page_metrics import REVIEW_REVISION
from page_sources import JOB_PROTOCOL, PAGE_SECONDS, PROMPT_VERSION, PageFailure, PageSources, available_model
from page_vision import REASONING_EFFORT, REVIEW_POLICY
from extraction_errors import (
    BackendUnavailableError,
    DocumentRejectedError,
    ExtractionTimeoutError,
    PDF_CONVERSION_TIMEOUT_ERROR_CODE,
    PDF_EXTRACTION_FAILED_ERROR_CODE,
    classify_document_rejection,
    is_resource_failure,
)

APP_STATE: dict[str, Any] = {}
LOGGER = logging.getLogger("uvicorn.error")
CONVERT_SEMAPHORE: asyncio.Semaphore | None = None
GPU_REQUEST_CONCURRENCY = 1
DEFAULT_MAX_UPLOAD_BYTES = 128 * 1024 * 1024
DEFAULT_WORKER_SLOT_WAIT_TIMEOUT_SECS = 4.0 * 60.0 * 60.0
DEFAULT_CONVERSION_TIMEOUT_SECS = 60.0 * 60.0
# Set by the GPU gateway on every request it forwards, so the gateway's lock
# lease and this watchdog use the same limit.
CONVERSION_TIMEOUT_HEADER = "x-pdf-conversion-timeout-secs"
REQUEST_DEADLINE_HEADER = "x-pdf-request-deadline-unix-ms"
# The extractor stops Docling workers at the conversion deadline, so timeouts
# normally end there. This backstop only fires when a conversion thread is
# stuck past the deadline outside Docling; a thread cannot be stopped, so the
# service then exits and its supervisor restarts it.
CONVERSION_BACKSTOP_GRACE_SECS = 120.0
STUCK_CONVERSION_EXIT_DELAY_SECS = 2.0


class UploadTooLargeError(Exception):
    pass


class ConvertResponse(BaseModel):
    success: bool
    file_name: str
    markdown: str
    metadata: dict[str, Any]
    duration_ms: int


def document_error_response(exc: DocumentRejectedError) -> JSONResponse:
    return JSONResponse(
        status_code=422,
        content={
            "success": False,
            "error_code": exc.error_code,
            "error": exc.message,
            "metadata": {"error_code": exc.error_code},
        },
    )


def package_version(package_name: str) -> str:
    try:
        return version(package_name)
    except PackageNotFoundError:
        return "unknown"


def env_int(name: str, default: int) -> int:
    raw = os.environ.get(name)
    if raw is None or raw.strip() == "":
        return default
    try:
        return max(1, int(raw))
    except ValueError:
        LOGGER.warning("Invalid integer for %s=%r; using %d", name, raw, default)
        return default


def env_float(name: str, default: float) -> float:
    raw = os.environ.get(name)
    if raw is None or raw.strip() == "":
        return default
    try:
        return float(raw)
    except ValueError:
        LOGGER.warning("Invalid float for %s=%r; using %s", name, raw, default)
        return default


def worker_slot_wait_timeout_secs() -> float:
    return max(
        0.001,
        env_float("TEXT_EXTRACTION_WORKER_SLOT_WAIT_TIMEOUT_SECS", DEFAULT_WORKER_SLOT_WAIT_TIMEOUT_SECS),
    )


def conversion_timeout_secs() -> float:
    return max(
        1.0,
        env_float("TEXT_EXTRACTION_CONVERSION_TIMEOUT_SECS", DEFAULT_CONVERSION_TIMEOUT_SECS),
    )


def conversion_timeout_secs_for_request(request: Request) -> float:
    raw = request.headers.get(CONVERSION_TIMEOUT_HEADER)
    if raw is None or raw.strip() == "":
        return conversion_timeout_secs()
    try:
        value = float(raw)
    except ValueError:
        value = math.nan
    if not math.isfinite(value) or value < 1.0:
        raise HTTPException(status_code=400, detail=f"{CONVERSION_TIMEOUT_HEADER} must be at least 1 second.")
    return value


def root_path() -> str:
    configured = os.environ.get("TEXT_EXTRACTION_ROOT_PATH", "").strip()
    if not configured or configured == "/":
        return ""
    return "/" + configured.strip("/")


def build_runtime_summary() -> list[str]:
    return [
        f"python={platform.python_version()}",
        f"platform={platform.platform()}",
        f"fastapi={package_version('fastapi')}",
        f"uvicorn={package_version('uvicorn')}",
        f"cuda_visible_devices={os.environ.get('CUDA_VISIBLE_DEVICES', '<unset>')}",
        f"max_concurrency={GPU_REQUEST_CONCURRENCY}",
        f"worker_slot_wait_timeout_secs={worker_slot_wait_timeout_secs()}",
        f"pdf_prompt={PROMPT_VERSION}",
        f"reviewer={REVIEW_POLICY}",
        f"revision={REVIEW_REVISION}",
        f"pdf_reasoning_effort={REASONING_EFFORT}",
        f"conversion_timeout_secs={conversion_timeout_secs()}",
        f"ocr_lang={os.environ.get('TEXT_EXTRACTION_OCR_LANG') or 'english'}",
        f"max_upload_bytes={max_upload_bytes()}",
    ]


async def exit_process_after_delay(delay_secs: float, exit_code: int) -> None:
    await asyncio.sleep(delay_secs)
    os._exit(exit_code)


def conversion_timeout_rejection(timeout_secs: float) -> DocumentRejectedError:
    return DocumentRejectedError(
        PDF_CONVERSION_TIMEOUT_ERROR_CODE,
        f"PDF conversion exceeded the {timeout_secs:.0f} second timeout. "
        "The PDF may be too large or complex for automatic extraction.",
    )


def schedule_stuck_conversion_exit(file_name: str, timeout_secs: float) -> None:
    if APP_STATE.get("restart_scheduled"):
        return
    APP_STATE["restart_scheduled"] = True
    extractor = APP_STATE.get("extractor")
    if extractor is not None:
        extractor.docling.cancel()
    LOGGER.error(
        "Text extraction conversion for file=%s is stuck %.0f seconds past its %.0f second limit; "
        "terminating service process so the supervisor can restart it.",
        file_name,
        CONVERSION_BACKSTOP_GRACE_SECS,
        timeout_secs,
    )
    asyncio.create_task(exit_process_after_delay(STUCK_CONVERSION_EXIT_DELAY_SECS, 124))


@asynccontextmanager
async def lifespan(_: FastAPI):
    global CONVERT_SEMAPHORE
    extractor = PdfExtractor()
    LOGGER.info("Text extraction startup: %s", " ".join(build_runtime_summary()))
    if os.environ.get(DEBUG_DIR, "").strip():
        scope = "All PDF readings, including clean successes," if capture_all() else "Failed and flagged PDF readings"
        LOGGER.warning("%s enabled (replay=%d). %s will save private document content, including potentially "
                       "hidden PDF text, on this host.", DEBUG_DIR, REPLAY_VERSION, scope)
    elif capture_all():
        LOGGER.warning("%s ignored. Set %s to enable private PDF reports.", DEBUG_ALL, DEBUG_DIR)
    try:
        extractor.load()
        APP_STATE["extractor"] = extractor
        CONVERT_SEMAPHORE = asyncio.Semaphore(GPU_REQUEST_CONCURRENCY)
        APP_STATE["native_request_slots"] = asyncio.Semaphore(2)
        APP_STATE["page_sources"] = PageSources()
        yield
    finally:
        if sources := APP_STATE.get("page_sources"):
            await sources.close()
        CONVERT_SEMAPHORE = None
        APP_STATE.clear()
        extractor.close()


app = FastAPI(
    title="Infumap Text Extraction Service",
    version=SERVICE_VERSION,
    lifespan=lifespan,
    root_path=root_path(),
)


def max_upload_bytes() -> int:
    return max(1, env_int("TEXT_EXTRACTION_MAX_UPLOAD_BYTES", DEFAULT_MAX_UPLOAD_BYTES))


def rooted_path(request: Request, suffix: str) -> str:
    current_root = request.scope.get("root_path", "").rstrip("/")
    if not current_root:
        return suffix
    return f"{current_root}{suffix}"


def decode_header_value(value: bytes | str | None) -> str | None:
    if value is None:
        return None
    if isinstance(value, bytes):
        decoded = value.decode("utf-8", errors="replace")
    else:
        decoded = str(value)
    normalized = decoded.strip()
    return normalized or None


def close_pdfium_object(value: Any) -> None:
    if value is None:
        return
    close = getattr(value, "close", None) or getattr(value, "__exit__", None)
    if not callable(close):
        return
    try:
        if getattr(close, "__name__", "") == "__exit__":
            close(None, None, None)
        else:
            close()
    except Exception:
        pass


def reject_unprocessable_pdf(file_bytes: bytes) -> None:
    try:
        import pypdfium2 as pdfium
    except (ImportError, OSError) as exc:
        raise BackendUnavailableError(f"PDFium is unavailable: {exc}") from exc

    pdf = None
    try:
        pdf = pdfium.PdfDocument(file_bytes)
    except Exception as exc:
        if is_resource_failure(str(exc)):
            raise BackendUnavailableError(f"PDFium failed: {exc}") from exc
        rejection = classify_document_rejection(exc)
        if rejection is None:
            return
        error_code, message = rejection
        raise DocumentRejectedError(error_code, message) from exc
    finally:
        close_pdfium_object(pdf)


def convert_file_bytes(
    file_bytes: bytes, file_name: str, deadline: float, *,
    native_only: bool = False, reconstruction: int | Literal["all"] | None = None,
    worker_wait_ms: int = 0,
) -> ConvertResponse:
    started_at = time.perf_counter()
    file_size_bytes = len(file_bytes)
    log_name = file_name if reconstruction is None else "<reconstruction>"
    LOGGER.info("Starting conversion: file=%s size_bytes=%d", log_name, file_size_bytes)
    if reconstruction is None:
        reject_unprocessable_pdf(file_bytes)
    try:
        extractor: PdfExtractor = APP_STATE["extractor"]
        if reconstruction == "all":
            markdown, metadata = extractor.reconstruct_document(file_bytes, deadline=deadline)
            # One slot covers the whole direct request, regardless of page count.
            metadata["worker_wait_ms"] = worker_wait_ms
        elif reconstruction is not None:
            markdown, metadata = extractor.reconstruct_page(
                file_bytes, reconstruction, deadline=deadline, worker_wait_ms=worker_wait_ms,
            )
        else:
            convert = extractor.convert_native if native_only else extractor.convert
            markdown, metadata = convert(file_bytes, file_name, deadline=deadline)
        duration_ms = int((time.perf_counter() - started_at) * 1000)
        if reconstruction == "all":
            metadata["elapsed_ms"] = duration_ms + worker_wait_ms
            metadata["ms_per_usable_page"] = round(metadata["elapsed_ms"] / metadata["page_count"])
        page_count = metadata.get("page_count")
        page_stats = metadata.get("page_stats")
        if isinstance(page_stats, list):
            page_count = len(page_stats)
        LOGGER.info(
            "Completed conversion: file=%s size_bytes=%d duration_ms=%d markdown_chars=%d page_count=%s",
            log_name,
            file_size_bytes,
            duration_ms,
            len(markdown),
            page_count if page_count is not None else "unknown",
        )

        return ConvertResponse(
            success=True,
            file_name=file_name,
            markdown=markdown,
            metadata=metadata,
            duration_ms=duration_ms,
        )
    except DocumentRejectedError as exc:
        duration_ms = int((time.perf_counter() - started_at) * 1000)
        LOGGER.warning(
            "Rejected PDF: file=%s size_bytes=%d duration_ms=%d error_code=%s reason=%s",
            log_name,
            file_size_bytes,
            duration_ms,
            exc.error_code,
            exc.message if reconstruction is None else "<private>",
            exc_info=reconstruction is None and exc.error_code == PDF_EXTRACTION_FAILED_ERROR_CODE,
        )
        raise
    except Exception as exc:
        duration_ms = int((time.perf_counter() - started_at) * 1000)
        rejection = classify_document_rejection(exc)
        if rejection is not None:
            error_code, rejection_reason = rejection
            LOGGER.warning(
                "Skipping unprocessable PDF: file=%s size_bytes=%d duration_ms=%d error_code=%s reason=%s",
                log_name,
                file_size_bytes,
                duration_ms,
                error_code,
                rejection_reason if reconstruction is None else "<private>",
            )
            raise DocumentRejectedError(error_code, rejection_reason) from exc
        LOGGER.error(
            "Conversion failed: file=%s size_bytes=%d duration_ms=%d",
            log_name,
            file_size_bytes,
            duration_ms,
            exc_info=reconstruction is None,
        )
        raise exc


async def read_multipart_upload(request: Request) -> tuple[str, str | None, bytes]:
    content_type_header = request.headers.get("content-type", "")
    parsed_content_type, params = parse_options_header(content_type_header.encode("latin-1"))
    if parsed_content_type != b"multipart/form-data":
        raise HTTPException(status_code=400, detail="Expected multipart/form-data.")

    boundary = params.get(b"boundary")
    if not boundary:
        raise HTTPException(status_code=400, detail="Missing multipart boundary.")

    upload_limit = max_upload_bytes()
    body_limit = upload_limit + 1024 * 1024

    current_headers: dict[bytes, bytes] = {}
    header_name_parts: list[bytes] = []
    header_value_parts: list[bytes] = []
    collecting_target_file = False
    seen_target_file = False
    file_name: str | None = None
    file_content_type: str | None = None
    file_bytes = bytearray()

    def on_part_begin() -> None:
        nonlocal current_headers, collecting_target_file
        current_headers = {}
        collecting_target_file = False

    def on_header_begin() -> None:
        header_name_parts.clear()
        header_value_parts.clear()

    def on_header_field(data: bytes, start: int, end: int) -> None:
        header_name_parts.append(data[start:end])

    def on_header_value(data: bytes, start: int, end: int) -> None:
        header_value_parts.append(data[start:end])

    def on_header_end() -> None:
        if not header_name_parts:
            return
        header_name = b"".join(header_name_parts).strip().lower()
        header_value = b"".join(header_value_parts).strip()
        current_headers[header_name] = header_value

    def on_headers_finished() -> None:
        nonlocal collecting_target_file, file_name, file_content_type

        disposition = current_headers.get(b"content-disposition", b"")
        disposition_type, disposition_params = parse_options_header(disposition)
        if disposition_type != b"form-data":
            return

        current_field_name = decode_header_value(disposition_params.get(b"name"))
        if current_field_name != "file":
            return

        if seen_target_file:
            raise ValueError("Multipart request contained more than one 'file' part.")

        collecting_target_file = True
        current_file_name = decode_header_value(disposition_params.get(b"filename"))
        file_name = Path(current_file_name or "upload").name
        file_content_type = decode_header_value(current_headers.get(b"content-type"))

    def on_part_data(data: bytes, start: int, end: int) -> None:
        if not collecting_target_file:
            return
        chunk = data[start:end]
        if len(file_bytes) + len(chunk) > upload_limit:
            raise UploadTooLargeError(
                f"Uploaded PDF exceeds the in-memory limit of {upload_limit} bytes. "
                "Increase TEXT_EXTRACTION_MAX_UPLOAD_BYTES if needed."
            )
        file_bytes.extend(chunk)

    def on_part_end() -> None:
        nonlocal seen_target_file
        if collecting_target_file:
            seen_target_file = True

    parser = MultipartParser(
        boundary,
        callbacks={
            "on_part_begin": on_part_begin,
            "on_part_data": on_part_data,
            "on_part_end": on_part_end,
            "on_header_begin": on_header_begin,
            "on_header_field": on_header_field,
            "on_header_value": on_header_value,
            "on_header_end": on_header_end,
            "on_headers_finished": on_headers_finished,
        },
        max_size=float(body_limit),
    )

    try:
        async for chunk in request.stream():
            if not chunk:
                continue
            parser.write(chunk)
        parser.finalize()
    except UploadTooLargeError:
        raise
    except HTTPException:
        raise
    except Exception as exc:
        raise HTTPException(status_code=400, detail=f"Could not parse multipart upload: {exc}") from exc

    if not seen_target_file:
        raise HTTPException(status_code=422, detail="Missing multipart form field 'file'.")

    if not file_bytes:
        raise HTTPException(status_code=422, detail="Uploaded file was empty.")

    return file_name or "upload", file_content_type, bytes(file_bytes)


@app.get("/")
async def root(request: Request) -> dict[str, str]:
    return {
        "service": "infumap-text-extraction",
        "docs": rooted_path(request, "/docs"),
        "health": rooted_path(request, "/healthz"),
        "gpu_tools": rooted_path(request, "/gpu-tools"),
        "pdf_extract": rooted_path(request, "/pdf-extract"),
        "pdf_extract_native": rooted_path(request, "/pdf-extract-native"),
        "convert": rooted_path(request, "/convert"),
    }


@app.get("/gpu-tools")
async def gpu_tools() -> dict[str, Any]:
    document = {
        "schema_version": 1,
        "service": "infumap-pdf-extract",
        "endpoints": [
            {
                "id": "pdf_extract",
                "method": "POST",
                "path": "/pdf-extract",
                "description": "Extract Markdown text from an uploaded PDF.",
            },
            {
                "id": "pdf_extract_native",
                "policy": "native_only",
                "policy_version": NATIVE_ONLY_POLICY_VERSION,
                "request_deadline_header": REQUEST_DEADLINE_HEADER,
                "method": "POST",
                "path": "/pdf-extract-native",
                "description": "Extract complete native PDF text as Markdown without OCR; reject unreadable text.",
            },
        ],
    }
    if not APP_STATE.get("restart_scheduled") and (backend := await available_model()):
        document["endpoints"].append({
            "id": "pdf_reconstruct", "method": "POST", "path": "/pdf-reconstruct",
            "model": backend.model, "prompt_version": PROMPT_VERSION, "sources_path": "/pdf-reconstruct/sources",
            "page_timeout_secs": PAGE_SECONDS, "job_protocol": JOB_PROTOCOL,
        })
    return document


@app.post("/pdf-reconstruct/sources")
async def upload_source(request: Request):
    if request.headers.get("x-pdf-job-protocol") != str(JOB_PROTOCOL):
        raise HTTPException(409, "PDF job protocol mismatch. Update the PDF service and gateway together.")
    if request.headers.get("x-pdf-prompt-version") != str(PROMPT_VERSION):
        raise HTTPException(409, "PDF prompt version mismatch. Update the PDF service and gateway together.")
    try:
        return await APP_STATE["page_sources"].upload(request, read_multipart_upload)
    except asyncio.TimeoutError as exc:
        raise HTTPException(408, "PDF upload timed out.") from exc
    except UploadTooLargeError as exc:
        raise HTTPException(413, str(exc)) from exc
    except DocumentRejectedError as exc:
        return document_error_response(exc)
    except BackendUnavailableError as exc:
        raise HTTPException(503, str(exc)) from exc


@app.post("/pdf-reconstruct/sources/{key}/pages/{number}")
async def reconstruct_source_page(key: str, number: int, request: Request):
    if CONVERT_SEMAPHORE is None or APP_STATE.get("restart_scheduled"):
        raise HTTPException(503, "PDF extraction service is unavailable.")
    sources = APP_STATE["page_sources"]

    async def watch_gateway():
        # A crashed gateway cannot issue DELETE. Stop its worker before a
        # replacement job spends its page deadline waiting for the PDF slot.
        while True:
            await asyncio.sleep(2)
            if await request.is_disconnected():
                await sources.drop(key)
                return

    watcher = asyncio.create_task(watch_gateway())
    try:
        wait = request.headers.get("x-pdf-gateway-wait-ms", "")
        return await sources.page(
            key, number, CONVERT_SEMAPHORE, conversion_timeout_secs_for_request(request),
            gateway_wait_ms=int(wait) if len(wait) <= 9 and wait.isascii() and wait.isdigit() else 0,
        )
    except PageFailure as exc:
        return JSONResponse(status_code=422, content={
            "success": False, "failure_scope": "page", "page_number": number,
            "error_code": exc.error_code, "error": exc.message,
        })
    except DocumentRejectedError as exc:
        return document_error_response(exc)
    except BackendUnavailableError as exc:
        raise HTTPException(503, str(exc)) from exc
    finally:
        watcher.cancel()
        await asyncio.gather(watcher, return_exceptions=True)


@app.delete("/pdf-reconstruct/sources/{key}")
async def drop_source(key: str):
    await APP_STATE["page_sources"].drop(key)
    return {"success": True}


@app.get("/healthz")
async def healthz() -> dict[str, bool]:
    return {"ok": "extractor" in APP_STATE and not APP_STATE.get("restart_scheduled", False)}


@app.post("/pdf-extract", response_model=ConvertResponse)
@app.post("/convert", response_model=ConvertResponse)
async def convert_upload(request: Request) -> ConvertResponse:
    return await handle_convert_upload(request, native_only=False)


@app.post("/pdf-extract-native", response_model=ConvertResponse)
async def convert_native_upload(request: Request) -> ConvertResponse:
    return await handle_convert_upload(request, native_only=True)


@app.post("/pdf-reconstruct-page", response_model=ConvertResponse)
async def reconstruct_page_upload(
    request: Request, page: int = Query(..., ge=1, description="Physical PDF page, starting at 1")
) -> ConvertResponse:
    """Reconstruct one page from a multipart file upload using the shared vision model."""
    return await handle_convert_upload(request, native_only=False, reconstruction=page)


@app.post("/pdf-reconstruct", response_model=ConvertResponse)
async def reconstruct_upload(request: Request) -> ConvertResponse:
    """Return verified Markdown only when every physical page has a result."""
    return await handle_convert_upload(request, native_only=False, reconstruction="all")


async def handle_convert_upload(
    request: Request, *, native_only: bool, reconstruction: int | Literal["all"] | None = None
) -> ConvertResponse:
    request_started_at = time.perf_counter()
    try:
        conversion_timeout = conversion_timeout_secs_for_request(request)
        if native_only and request.headers.get(REQUEST_DEADLINE_HEADER) is not None:
            return await handle_native_with_deadline(request, conversion_timeout)
        upload_started_at = time.perf_counter()
        file_name, content_type, upload_bytes = await read_multipart_upload(request)
        log_name = file_name if reconstruction is None else "<reconstruction>"
        upload_size_bytes = len(upload_bytes)
        upload_duration_ms = int((time.perf_counter() - upload_started_at) * 1000)
        LOGGER.info(
            "Received in-memory text extraction upload: file=%s content_type=%s size_bytes=%d upload_ms=%d",
            log_name,
            (content_type or "<unset>") if reconstruction is None else "<private>",
            upload_size_bytes,
            upload_duration_ms,
        )
        semaphore = CONVERT_SEMAPHORE
        if semaphore is None or APP_STATE.get("restart_scheduled"):
            raise HTTPException(status_code=503, detail="Text extraction service is not ready.")
        semaphore_wait_started_at = time.perf_counter()
        if semaphore.locked():
            LOGGER.info(
                "Text extraction request waiting for worker slot: file=%s size_bytes=%d",
                log_name,
                upload_size_bytes,
            )
        slot_wait_timeout_secs = worker_slot_wait_timeout_secs()
        try:
            await asyncio.wait_for(semaphore.acquire(), timeout=slot_wait_timeout_secs)
        except asyncio.TimeoutError as exc:
            semaphore_wait_ms = int((time.perf_counter() - semaphore_wait_started_at) * 1000)
            raise HTTPException(
                status_code=503,
                detail=f"Text extraction worker slot was busy for {semaphore_wait_ms} ms. Try again later.",
            ) from exc

        try:
            if APP_STATE.get("restart_scheduled"):
                raise HTTPException(status_code=503, detail="Text extraction worker is restarting.")
            semaphore_wait_ms = int((time.perf_counter() - semaphore_wait_started_at) * 1000)
            request_age_ms = int((time.perf_counter() - request_started_at) * 1000)
            LOGGER.info(
                "Dispatching text extraction conversion: file=%s size_bytes=%d request_age_ms=%d semaphore_wait_ms=%d "
                "conversion_timeout_secs=%g",
                log_name,
                upload_size_bytes,
                request_age_ms,
                semaphore_wait_ms,
                conversion_timeout,
            )
            try:
                return await asyncio.wait_for(
                    asyncio.to_thread(
                        convert_file_bytes,
                        upload_bytes,
                        file_name,
                        time.monotonic() + conversion_timeout,
                        native_only=native_only,
                        reconstruction=reconstruction,
                        worker_wait_ms=semaphore_wait_ms,
                    ),
                    timeout=conversion_timeout + CONVERSION_BACKSTOP_GRACE_SECS,
                )
            # ExtractionTimeoutError subclasses TimeoutError, which is also
            # asyncio.TimeoutError, so it must be handled first.
            except ExtractionTimeoutError as exc:
                raise conversion_timeout_rejection(conversion_timeout) from exc
            except asyncio.TimeoutError as exc:
                schedule_stuck_conversion_exit(log_name, conversion_timeout)
                raise conversion_timeout_rejection(conversion_timeout) from exc
        finally:
            semaphore.release()
    except BackendUnavailableError as exc:
        raise HTTPException(status_code=503, detail=str(exc)) from exc
    except UploadTooLargeError as exc:
        raise HTTPException(status_code=413, detail=str(exc)) from exc
    except DocumentRejectedError as exc:
        return document_error_response(exc)
    except HTTPException:
        raise
    except Exception as exc:
        raise HTTPException(status_code=500, detail=str(exc)) from exc


def native_request_deadline(request: Request) -> float:
    """Optional native-only protocol; legacy upload timing remains unchanged."""
    try:
        remaining = float(request.headers[REQUEST_DEADLINE_HEADER]) / 1000.0 - time.time()
    except (ValueError, KeyError):
        remaining = math.nan
    if not math.isfinite(remaining) or remaining > 86400:
        raise HTTPException(status_code=400, detail="Invalid native PDF request deadline.")
    if remaining <= 0:
        raise HTTPException(status_code=408, detail="Native PDF request deadline expired before dispatch.")
    return time.monotonic() + remaining


def native_remaining(deadline: float) -> float:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise HTTPException(status_code=408, detail="Native PDF request deadline expired before dispatch.")
    return remaining


async def handle_native_with_deadline(request: Request, conversion_timeout: float) -> ConvertResponse:
    deadline = native_request_deadline(request)
    slots = APP_STATE.get("native_request_slots")
    if slots is None:
        raise HTTPException(status_code=503, detail="Native PDF service is not ready.")
    try:
        await asyncio.wait_for(slots.acquire(), timeout=min(0.1, native_remaining(deadline)))
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=503, detail="Native PDF upload capacity is busy; retry later.") from exc
    try:
        return await native_conversion_owned(request, conversion_timeout, deadline)
    finally:
        slots.release()


async def native_conversion_owned(request: Request, conversion_timeout: float, deadline: float) -> ConvertResponse:
    try:
        file_name, _, upload_bytes = await asyncio.wait_for(read_multipart_upload(request), native_remaining(deadline))
        semaphore = CONVERT_SEMAPHORE
        if semaphore is None or APP_STATE.get("restart_scheduled"):
            raise HTTPException(status_code=503, detail="Text extraction service is not ready.")
        await asyncio.wait_for(semaphore.acquire(), min(worker_slot_wait_timeout_secs(), native_remaining(deadline)))
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=408, detail="Native PDF upload/queue deadline exceeded.") from exc
    try:
        native_remaining(deadline)
        if APP_STATE.get("restart_scheduled") or await request.is_disconnected():
            raise HTTPException(status_code=503, detail="Native PDF request is no longer dispatchable.")
        budget = min(conversion_timeout, native_remaining(deadline))
        work = asyncio.create_task(asyncio.to_thread(
            convert_file_bytes, upload_bytes, file_name, time.monotonic() + budget, native_only=True,
        ))
        try:
            return await asyncio.wait_for(asyncio.shield(work), timeout=budget + 1.0)
        except asyncio.CancelledError:
            # A conversion thread cannot be cancelled by dropping its awaiter.
            # Retain the worker slot until its own deadline stops the subprocess.
            try:
                await asyncio.wait_for(asyncio.shield(work), timeout=max(0.001, deadline - time.monotonic()) + 1.0)
            except ExtractionTimeoutError:
                pass  # Normal worker deadline; its subprocess has been reaped.
            except asyncio.TimeoutError:
                schedule_stuck_conversion_exit(file_name, budget)
            except Exception:
                pass
            raise
        except ExtractionTimeoutError as exc:
            raise conversion_timeout_rejection(budget) from exc
        except asyncio.TimeoutError as exc:
            schedule_stuck_conversion_exit(file_name, budget)
            raise conversion_timeout_rejection(budget) from exc
    finally:
        semaphore.release()

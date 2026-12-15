# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Short-lived, memory-only PDF sources for gateway-scheduled pages."""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
import re
import signal
import sys
import time
import uuid
from dataclasses import dataclass
from pathlib import Path

import httpx
from fastapi import HTTPException

from extraction_errors import (
    BackendUnavailableError, DocumentRejectedError, PDF_CONVERSION_TIMEOUT_ERROR_CODE, PDF_TOO_LARGE_ERROR_CODE,
    PDF_EXTRACTION_FAILED_ERROR_CODE, PDF_UNREADABLE_ERROR_CODE,
)
from extractor import PdfExtractor
from page_metrics import PageTimer
from page_vision import PROMPT_VERSION, server_url, shared_model

MAX_PAGES = 2000
JOB_PROTOCOL = 2
PAGE_SECONDS = 900
IDLE_SECONDS = 1800


@dataclass(frozen=True)
class VisionBackend:
    model: str
    fingerprint: str
    quantization: str | None = None


def vision_model() -> VisionBackend:
    identity = {}
    with httpx.Client(base_url=server_url(), trust_env=False, timeout=1.5) as client:
        model = shared_model(client, vision_identity=identity)
    # The server alias can hide the quantization. Extract the label from
    # the GGUF filename, including sharded models, without exposing its path.
    filename = Path(identity.get("path") or "").name.upper()
    quant = re.search(r"(?:^|[-.])((?:UD-)?(?:I?Q[0-9][A-Z0-9_]*|BF16|F16|F32))(?=[-.]|$)", filename)
    fingerprint = hashlib.sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()
    return VisionBackend(model, fingerprint, quant.group(1) if quant else None)


async def available_model() -> VisionBackend | None:
    try:
        return await asyncio.wait_for(asyncio.to_thread(vision_model), 3)
    except (BackendUnavailableError, asyncio.TimeoutError, httpx.HTTPError, ValueError, TypeError, KeyError, AttributeError):
        return None


async def run_worker(data: bytes, page: int, seconds: float) -> dict:
    deadline = time.monotonic() + seconds
    process = await asyncio.create_subprocess_exec(
        sys.executable, str(Path(__file__).with_name("page_worker.py")), str(page), str(deadline),
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, start_new_session=True,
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
                # A cancellation during native parsing must stop the Docling
                # helper as well as the page worker waiting for its output.
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            # Drain any output already in the pipe after cancelling communicate().
            await process.communicate()


@dataclass
class Source:
    data: bytes
    sha256: str
    backend: VisionBackend
    count: int
    last_used: float
    task: asyncio.Task | None = None

    async def check_backend(self):
        current = await available_model()
        if current is None:
            raise BackendUnavailableError("The shared vision model is unavailable.")
        if current != self.backend:
            raise HTTPException(409, "Vision model changed during reconstruction.")


class PageFailure(DocumentRejectedError):
    """The source and model are still usable for the next physical page."""


class PageSources:
    def __init__(self):
        self.sources: dict[str, Source] = {}
        self.uploading = False
        self.cleanup = asyncio.create_task(self.reap())

    async def reap(self):
        while True:
            await asyncio.sleep(60)
            for key, source in list(self.sources.items()):
                if not source.task and time.monotonic() - source.last_used > IDLE_SECONDS:
                    await self.drop(key)

    async def close(self):
        self.cleanup.cancel()
        await asyncio.gather(self.cleanup, return_exceptions=True)
        for key in list(self.sources):
            await self.drop(key)

    async def drop(self, key: str):
        source = self.sources.pop(key, None)
        if source and source.task:
            source.task.cancel()
            await asyncio.gather(source.task, return_exceptions=True)

    async def upload(self, request, reader) -> dict:
        if self.uploading or len(self.sources) >= 4:
            raise HTTPException(503, "PDF reconstruction source slots are busy.")
        self.uploading = True
        try:
            backend = await available_model()
            if not backend:
                raise HTTPException(503, "The shared vision model is unavailable.")
            _, _, data = await asyncio.wait_for(reader(request), 120)
            # Open untrusted PDFs only in the isolated worker, including the count probe.
            result = await run_worker(data, 0, 30)
            if "error_code" in result:
                raise DocumentRejectedError(result["error_code"], result["message"])
            count = result.get("page_count")
            if not count:
                raise BackendUnavailableError(result.get("backend_error", "Could not count PDF pages."))
            if count > MAX_PAGES:
                raise DocumentRejectedError(PDF_TOO_LARGE_ERROR_CODE, f"PDF exceeds {MAX_PAGES} pages.")
            key = uuid.uuid4().hex
            digest = (await asyncio.to_thread(hashlib.sha256, data)).hexdigest()
            self.sources[key] = Source(data, digest, backend, count, time.monotonic())
            return {"source_id": key, "source_sha256": digest, "page_count": count, "job_protocol": JOB_PROTOCOL,
                    "model": backend.model, "model_fingerprint": backend.fingerprint, "prompt_version": PROMPT_VERSION}
        finally:
            self.uploading = False

    async def page(
        self, key: str, number: int, semaphore: asyncio.Semaphore, seconds: float, *, gateway_wait_ms: int = 0,
    ) -> dict:
        source = self.sources.get(key)
        if not source:
            raise HTTPException(404, "Reconstruction source expired.")
        if not 1 <= number <= source.count or source.task:
            raise HTTPException(409, "Invalid page or source already in use.")
        budget = min(seconds, PAGE_SECONDS)
        timer = PageTimer(number, gateway_wait_ms=gateway_wait_ms)
        timer.metadata["page_count"] = source.count
        reading = False

        async def convert():
            nonlocal reading
            started = time.monotonic()
            async with semaphore:
                timer.start_processing()
                await source.check_backend()
                reading = True
                result = await run_worker(source.data, number, budget)
                reading = False
                await source.check_backend()
                markdown, metadata = PdfExtractor.page_result(result, number, timer)
                if (metadata.get("model", source.backend.model) != source.backend.model
                        or metadata["prompt_version"] != PROMPT_VERSION or metadata["page_count"] != source.count):
                    raise HTTPException(409, "PDF reconstruction identity changed.")
                metadata["model"] = source.backend.model
                metadata["source_sha256"] = source.sha256
                metadata["quantization"] = source.backend.quantization
                return {"success": True, "markdown": markdown, "metadata": metadata,
                        "duration_ms": int((time.monotonic() - started) * 1000)}

        source.task = asyncio.create_task(convert())
        try:
            with timer:
                try:
                    return await asyncio.wait_for(source.task, budget)
                except asyncio.TimeoutError as exc:
                    if not reading:
                        raise BackendUnavailableError("Timed out waiting for the PDF service.") from exc
                    await source.check_backend()
                    raise PageFailure(PDF_CONVERSION_TIMEOUT_ERROR_CODE, f"Page {number} timed out.") from exc
                except DocumentRejectedError as exc:
                    # Upload already opened and counted the document. Only
                    # explicitly local reading/rendering errors can be skipped.
                    if exc.error_code not in (PDF_EXTRACTION_FAILED_ERROR_CODE, PDF_CONVERSION_TIMEOUT_ERROR_CODE,
                                              PDF_UNREADABLE_ERROR_CODE):
                        raise
                    if reading:
                        await source.check_backend()
                    raise PageFailure(exc.error_code, exc.message) from exc
        except asyncio.CancelledError:
            if key not in self.sources:
                raise HTTPException(409, "PDF reconstruction cancelled.")
            raise
        finally:
            source.task = None
            source.last_used = time.monotonic()

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Ephemeral reconstruction runs. The caller durably checkpoints the ordered prefix."""

from __future__ import annotations

import asyncio
import hashlib
import json
import logging
import time
import uuid
from dataclasses import dataclass, field

import httpx
from fastapi import APIRouter, HTTPException, Query, Request
from fastapi.responses import JSONResponse, Response

LOGGER = logging.getLogger("uvicorn.error")
PATH = "/pdf-reconstruct/jobs"
SOURCES = "/pdf-reconstruct/sources"
PROMPT_VERSION = 3
router = APIRouter(prefix=PATH)
PAGE_SECONDS = 900
MAX_BODY = 129 * 1024 * 1024
MAX_RESULT = 32 * 1024 * 1024
RETENTION = 1800


@dataclass
class Job:
    job_id: str
    key: str
    source_id: str
    info: dict
    resumed: int
    started: float
    gateway_wait_ms: int = 0
    status: str = "queued"
    pages: list[bytes] = field(default_factory=list)
    size: int = 0
    error: str | None = None
    error_code: str | None = None
    task: asyncio.Task | None = None
    ended: float | None = None

    def payload(self):
        elapsed_ms = round(((self.ended or time.monotonic()) - self.started) * 1000)
        # Charge retries and failed work to this run, without credit for pages
        # already saved by the caller before the upload.
        return dict(self.info, job_id=self.job_id, status=self.status, resumed_pages=self.resumed,
                    elapsed_ms=elapsed_ms, gateway_wait_ms=self.gateway_wait_ms,
                    ms_per_usable_page=round(elapsed_ms / len(self.pages)) if self.pages else None,
                    completed_pages=self.resumed + len(self.pages), error=self.error, error_code=self.error_code)

    def fail(self, error: str, code: str = "pdf_extraction_failed"):
        if self.status != "cancelled":
            self.status, self.error, self.error_code = "failed", error, code


class ReconstructionJobs:
    def __init__(self, client, lock, upstream: str, wait_seconds: float):
        self.client = client
        self.lock = lock
        self.base = upstream.rstrip("/")
        self.wait_seconds = min(wait_seconds, 600)
        self.jobs: dict[str, Job] = {}
        self.uploading = False
        self.reaper = asyncio.create_task(self.reap())

    async def capability(self) -> dict | None:
        try:
            response = await self.client.get(self.base + "/gpu-tools", timeout=4)
            doc = response.raise_for_status().json()
            for entry in doc["endpoints"]:
                if (doc["schema_version"] == 1 and entry["id"] == "pdf_reconstruct"
                        and entry.get("sources_path") == SOURCES and entry.get("model")
                        and entry.get("prompt_version") == PROMPT_VERSION):
                    return {"id": "pdf_reconstruct_jobs", "method": "POST", "path": PATH,
                            "service": "pdf_extract", "model": entry["model"],
                            "prompt_version": entry["prompt_version"]}
        except (httpx.HTTPError, ValueError, TypeError, KeyError, AttributeError):
            pass
        return None

    async def reap(self):
        while True:
            await asyncio.sleep(60)
            for key, job in list(self.jobs.items()):
                if job.ended and time.monotonic() - job.ended > RETENTION:
                    del self.jobs[key]

    async def close(self):
        self.reaper.cancel()
        tasks = [self.reaper]
        for job in self.jobs.values():
            if job.task and not job.task.done():
                job.task.cancel()
                tasks.append(job.task)
        await asyncio.gather(*tasks, return_exceptions=True)

    async def drop_source(self, source_id: str):
        try:
            await self.client.delete(f"{self.base}{SOURCES}/{source_id}", timeout=10)
        except httpx.HTTPError:
            pass  # The source also has an idle expiry if the gateway disappears.

    async def page(self, job: Job, number: int):
        queued = time.monotonic()
        try:
            lease = await self.lock.acquire(
                service_name="pdf_extract", path=PATH, method="POST", job_id=job.job_id,
                timeout_secs=self.wait_seconds, lease_secs=PAGE_SECONDS + 60,
            )
        except (Exception, asyncio.CancelledError) as exc:
            # Nothing reached the PDF service to emit a page summary.
            wait_ms = round((time.monotonic() - queued) * 1000)
            job.gateway_wait_ms += wait_ms
            LOGGER.info(
                "PDF page %d/%d outcome=%s warnings=0 elapsed_ms=%d gateway_wait_ms=%d worker_wait_ms=0 "
                "processing_ms=0 render_ms=- views=- calls=-",
                number, job.info["page_count"], type(exc).__name__, wait_ms, wait_ms,
            )
            raise
        try:
            job.gateway_wait_ms += lease.wait_ms
            if job.status == "cancelled":
                return
            job.status = "running"
            url = f"{self.base}{SOURCES}/{job.source_id}/pages/{number}"
            response = await self.client.post(url, headers={
                "x-pdf-conversion-timeout-secs": str(PAGE_SECONDS),
                "x-pdf-gateway-wait-ms": str(lease.wait_ms),
            }, timeout=PAGE_SECONDS + 15)
            if job.status == "cancelled":
                return
            if not response.is_success:
                if response.status_code == 404:
                    job.fail("PDF source expired.", "source_lost")
                    return
                if response.status_code == 409:
                    job.fail("Vision model changed.", "source_lost")
                    return
                error = response.json()
                job.fail(str(error.get("error") or error.get("detail") or f"Page {number} failed."),
                         error.get("error_code") or "pdf_extraction_failed")
                return
            page = response.json()
            meta = page["metadata"]
            if (not page["success"] or not meta["complete"] or meta["page_number"] != number
                    or any(meta[k] != job.info[k] for k in ("model", "prompt_version", "page_count", "source_sha256"))
                    or not page["markdown"].startswith(f"{{{number - 1}}}--------\n\n")):
                job.fail(f"Inconsistent result for page {number}.")
                return
            job.size += len(response.content)
            if job.size > MAX_RESULT or len(response.content) > 2 * 1024 * 1024:
                job.fail("Reconstruction result exceeds the memory limit.", "pdf_too_large")
                return
            job.pages.append(response.content)
        finally:
            await self.lock.release(lease)

    async def run(self, job: Job):
        deadline = time.monotonic() + 86400
        try:
            for number in range(job.resumed + 1, job.info["page_count"] + 1):
                if job.status == "cancelled":
                    return
                job.status = "queued"
                await asyncio.wait_for(self.page(job, number), deadline - time.monotonic())
                if job.status in ("failed", "cancelled"):
                    return
                # Give waiting image requests a turn before competing for a new lease.
                await asyncio.sleep(0.1)
            if job.status != "cancelled":
                job.status = "succeeded"
        except (asyncio.TimeoutError, httpx.TimeoutException):
            job.fail("Reconstruction deadline expired.", "pdf_conversion_timeout")
        except httpx.TransportError:
            job.fail("PDF service connection lost.", "source_lost")
        except asyncio.CancelledError:
            job.status = "cancelled"
            raise
        except Exception as exc:
            job.fail(f"Reconstruction failed on page {number}: {exc}")
        finally:
            job.ended = job.ended or time.monotonic()
            stats = job.payload()
            LOGGER.info(
                "PDF reconstruction job=%s outcome=%s usable_pages=%d resumed_pages=%d total_pages=%d "
                "elapsed_ms=%d gateway_wait_ms=%d ms_per_usable_page=%s",
                job.job_id, job.status, len(job.pages), job.resumed, job.info["page_count"],
                stats["elapsed_ms"], job.gateway_wait_ms, stats["ms_per_usable_page"],
            )
            await self.drop_source(job.source_id)

    def find(self, job_id: str) -> Job:
        if job_id not in self.jobs:
            raise HTTPException(404, "Unknown reconstruction job.")
        return self.jobs[job_id]


async def limited_body(request: Request):
    size = 0
    async for chunk in request.stream():
        size += len(chunk)
        if size > MAX_BODY:
            raise HTTPException(413, "PDF upload exceeds the gateway limit.")
        yield chunk


@router.post("")
async def submit(
    request: Request, resume_after: int = Query(0, ge=0), resume_token: str = "", prompt_version: int | None = None,
):
    # Older clients require a second reading and would reject every v3 page.
    # Reject them before reserving a source or starting inference.
    if prompt_version != PROMPT_VERSION:
        raise HTTPException(409, "PDF reconstruction requires prompt_version=3. Update Infumap and GPU tools together.")
    started = time.monotonic()
    service: ReconstructionJobs = request.app.state.reconstruction
    key = request.headers.get("idempotency-key", "")
    if key:
        for job in service.jobs.values():
            if job.key == key:
                return JSONResponse(job.payload(), status_code=200)
    if service.uploading or len(service.jobs) >= 16:
        raise HTTPException(503, "Reconstruction queue is full.")
    service.uploading = True
    try:
        response = await asyncio.wait_for(service.client.post(
            service.base + SOURCES, content=limited_body(request),
            headers={"content-type": request.headers.get("content-type", ""),
                     "x-pdf-prompt-version": str(PROMPT_VERSION)}, timeout=160,
        ), 165)
        if not response.is_success:
            return Response(response.content, status_code=response.status_code, media_type="application/json")
        info = response.json()
        source_id = info.pop("source_id")
        if info.get("prompt_version") != PROMPT_VERSION:
            await service.drop_source(source_id)
            raise HTTPException(409, "PDF prompt version mismatch. Update the PDF service and gateway together.")
        token = hashlib.sha256(json.dumps(info, sort_keys=True).encode()).hexdigest()
        resumed = resume_after if resume_token == token and resume_after <= info["page_count"] else 0
        info["resume_token"] = token
        job = Job(uuid.uuid4().hex, key, source_id, info, resumed, started)
        service.jobs[job.job_id] = job
        job.task = asyncio.create_task(service.run(job))
        return JSONResponse(job.payload(), status_code=202)
    except (httpx.HTTPError, asyncio.TimeoutError) as exc:
        raise HTTPException(503, "Could not upload PDF to the reconstruction service.") from exc
    finally:
        service.uploading = False


@router.get("/{job_id}")
async def status(request: Request, job_id: str):
    return request.app.state.reconstruction.find(job_id).payload()


@router.get("/{job_id}/pages/{number}")
async def page(request: Request, job_id: str, number: int):
    job = request.app.state.reconstruction.find(job_id)
    index = number - job.resumed - 1
    if not 0 <= index < len(job.pages):
        raise HTTPException(409, "Requested page is outside the available range.")
    return Response(job.pages[index], media_type="application/json")


@router.get("/{job_id}/result")
async def result(request: Request, job_id: str):
    job = request.app.state.reconstruction.find(job_id)
    if job.status != "succeeded":
        raise HTTPException(409, job.error or "Reconstruction is incomplete.")
    return {**job.payload(), "pages": [json.loads(data) for data in job.pages]}


@router.delete("/{job_id}")
async def cancel(request: Request, job_id: str):
    service = request.app.state.reconstruction
    job = service.find(job_id)
    if job.status in ("queued", "running"):
        job.status = "cancelled"
        job.ended = time.monotonic()
        await service.drop_source(job.source_id)
        if job.task:
            job.task.cancel()
    # The owner has either cancelled or durably saved all available pages.
    service.jobs.pop(job_id, None)
    return job.payload()

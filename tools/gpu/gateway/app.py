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
import json
import logging
import math
import os
import time
import uuid
from collections.abc import AsyncIterator
from contextlib import asynccontextmanager
from dataclasses import dataclass
from typing import Any

import httpx
from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import JSONResponse, Response, StreamingResponse
from starlette.requests import ClientDisconnect
from reconstruction import ReconstructionJobs, router as reconstruction_router

HOP_BY_HOP_HEADERS = {
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
}

LOGGER = logging.getLogger("uvicorn.error")
DEFAULT_UPSTREAM_READ_WRITE_TIMEOUT_SECS = 30.0 * 60.0
PDF_EXTRACT_UPSTREAM_READ_WRITE_TIMEOUT_SECS = 4.0 * 60.0 * 60.0
PDF_EXTRACT_JOB_UPSTREAM_READ_WRITE_TIMEOUT_SECS = 24.0 * 60.0 * 60.0
DEFAULT_GLOBAL_GPU_LOCK_WAIT_TIMEOUT_SECS = 5.0 * 60.0
DEFAULT_GLOBAL_GPU_LOCK_LEASE_SECS = 60.0 * 60.0
PDF_EXTRACT_JOB_RESULT_RETENTION_SECS = 6.0 * 60.0 * 60.0
# The per-PDF conversion limit. The gateway resolves it once per request and
# forwards it to pdf_extract in this header, so the pdf_extract watchdog and the
# gateway's lock lease for that request always use the same number.
PDF_CONVERSION_TIMEOUT_HEADER = "x-pdf-conversion-timeout-secs"
PDF_REQUEST_DEADLINE_HEADER = "x-pdf-request-deadline-unix-ms"
DEFAULT_PDF_CONVERSION_TIMEOUT_SECS = 60.0 * 60.0
MAX_PDF_CONVERSION_TIMEOUT_SECS = PDF_EXTRACT_JOB_UPSTREAM_READ_WRITE_TIMEOUT_SECS
# Covers the upload to pdf_extract and its response after the watchdog fires.
PDF_CONVERSION_LEASE_MARGIN_SECS = 5.0 * 60.0
LLM_SERVICE_NAME = "llm"
LLM_PUBLIC_BASE_PATH = "/llm/v1"
LLM_MODELS_REQUEST_TIMEOUT_SECS = 30.0


def env_float(name: str, default: float) -> float:
    raw = os.environ.get(name)
    if raw is None or raw.strip() == "":
        return default
    try:
        return float(raw)
    except ValueError:
        LOGGER.warning("Invalid float for %s=%r; using %s", name, raw, default)
        return default


def global_gpu_lock_wait_timeout_secs() -> float:
    return max(
        0.001,
        env_float("GPU_GATEWAY_LOCK_WAIT_TIMEOUT_SECS", DEFAULT_GLOBAL_GPU_LOCK_WAIT_TIMEOUT_SECS),
    )


def global_gpu_lock_lease_secs() -> float:
    return max(
        1.0,
        env_float("GPU_GATEWAY_LOCK_LEASE_SECS", DEFAULT_GLOBAL_GPU_LOCK_LEASE_SECS),
    )


def default_pdf_conversion_timeout_secs() -> float:
    # Same variable and default as the pdf_extract watchdog, which only applies
    # its own value to requests that do not come through the gateway.
    return min(
        MAX_PDF_CONVERSION_TIMEOUT_SECS,
        max(1.0, env_float("TEXT_EXTRACTION_CONVERSION_TIMEOUT_SECS", DEFAULT_PDF_CONVERSION_TIMEOUT_SECS)),
    )


def pdf_conversion_timeout_secs_for_request(request: Request) -> float:
    """The conversion limit a caller asked for, or the default."""
    raw = request.headers.get(PDF_CONVERSION_TIMEOUT_HEADER)
    if raw is None or raw.strip() == "":
        return default_pdf_conversion_timeout_secs()
    try:
        value = float(raw)
    except ValueError:
        value = math.nan
    if not math.isfinite(value) or value < 1.0 or value > MAX_PDF_CONVERSION_TIMEOUT_SECS:
        raise HTTPException(
            status_code=400,
            detail=(
                f"{PDF_CONVERSION_TIMEOUT_HEADER} must be a number of seconds from 1 to "
                f"{MAX_PDF_CONVERSION_TIMEOUT_SECS:.0f}."
            ),
        )
    return value


def with_pdf_conversion_timeout_header(headers: dict[str, str], timeout_secs: float) -> dict[str, str]:
    updated = {key: value for key, value in headers.items() if key.lower() != PDF_CONVERSION_TIMEOUT_HEADER}
    updated[PDF_CONVERSION_TIMEOUT_HEADER] = f"{timeout_secs:g}"
    return updated


def pdf_conversion_lease_secs(timeout_secs: float) -> float:
    return timeout_secs + PDF_CONVERSION_LEASE_MARGIN_SECS


def pdf_extract_job_upstream_timeout_secs() -> float:
    return max(
        1.0,
        env_float(
            "GPU_GATEWAY_PDF_EXTRACT_JOB_UPSTREAM_TIMEOUT_SECS",
            PDF_EXTRACT_JOB_UPSTREAM_READ_WRITE_TIMEOUT_SECS,
        ),
    )


@dataclass(frozen=True)
class ServiceProxy:
    service_name: str
    public_paths: tuple[str, ...]
    upstream_base_url: str
    upstream_path_overrides: dict[str, str] | None = None
    health_paths: tuple[str, ...] = ("/healthz",)
    upstream_read_write_timeout_secs: float = DEFAULT_UPSTREAM_READ_WRITE_TIMEOUT_SECS
    uses_global_gpu_lock: bool = True

    def upstream_path_for(self, public_path: str) -> str:
        if self.upstream_path_overrides and public_path in self.upstream_path_overrides:
            return self.upstream_path_overrides[public_path]
        return public_path


@dataclass
class PdfExtractJob:
    job_id: str
    request_body: bytes
    request_headers: dict[str, str]
    idempotency_key: str | None
    created_at: float
    updated_at: float
    conversion_timeout_secs: float
    status: str = "queued"
    wait_ms: int | None = None
    http_status: int | None = None
    response_body: bytes | None = None
    response_headers: dict[str, str] | None = None
    error: str | None = None


@dataclass(frozen=True)
class GpuLockLease:
    token: str
    service_name: str
    path: str
    method: str
    job_id: str | None
    acquired_at_unix_secs: float
    acquired_at_perf_secs: float
    wait_ms: int
    lease_secs: float


class GpuLockWaitTimeoutError(Exception):
    def __init__(self, wait_ms: int, holder: GpuLockLease | None) -> None:
        super().__init__("GPU gateway global lock wait timed out.")
        self.wait_ms = wait_ms
        self.holder = holder


class GlobalGpuLock:
    def __init__(self) -> None:
        self._condition = asyncio.Condition()
        self._lease: GpuLockLease | None = None

    def locked(self) -> bool:
        return self._lease is not None

    def holder(self) -> GpuLockLease | None:
        return self._lease

    def snapshot(self) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "enabled": True,
            "locked": self._lease is not None,
            "wait_timeout_secs": global_gpu_lock_wait_timeout_secs(),
            "lease_secs": global_gpu_lock_lease_secs(),
        }
        if self._lease is not None:
            payload["holder"] = gpu_lock_holder_payload(self._lease)
        return payload

    async def acquire(
        self,
        *,
        service_name: str,
        path: str,
        method: str,
        job_id: str | None,
        timeout_secs: float,
        lease_secs: float | None = None,
    ) -> GpuLockLease:
        """lease_secs overrides the global lease for requests with a known bound."""
        lease_secs = global_gpu_lock_lease_secs() if lease_secs is None else lease_secs
        wait_started_at = time.perf_counter()
        deadline = wait_started_at + timeout_secs
        async with self._condition:
            while True:
                now = time.perf_counter()
                existing = self._lease
                if existing is None:
                    return self._create_lease_locked(service_name, path, method, job_id, wait_started_at, lease_secs)

                held_secs = max(0.0, now - existing.acquired_at_perf_secs)
                if held_secs >= existing.lease_secs:
                    new_lease = self._create_lease_locked(
                        service_name, path, method, job_id, wait_started_at, lease_secs
                    )
                    LOGGER.error(
                        "GPU gateway global lock lease expired after %d ms; allowing new holder. "
                        "expired_holder=%s new_holder=%s",
                        int(held_secs * 1000),
                        describe_gpu_lock_holder(existing),
                        describe_gpu_lock_holder(new_lease),
                    )
                    self._condition.notify_all()
                    return new_lease

                remaining_secs = deadline - now
                if remaining_secs <= 0.0:
                    raise GpuLockWaitTimeoutError(int((now - wait_started_at) * 1000), existing)

                wait_secs = min(remaining_secs, max(0.001, existing.lease_secs - held_secs))
                try:
                    await asyncio.wait_for(self._condition.wait(), timeout=wait_secs)
                except asyncio.TimeoutError:
                    pass

    async def release(self, lease: GpuLockLease) -> bool:
        async with self._condition:
            if self._lease is None or self._lease.token != lease.token:
                return False
            self._lease = None
            self._condition.notify_all()
            return True

    def _create_lease_locked(
        self,
        service_name: str,
        path: str,
        method: str,
        job_id: str | None,
        wait_started_at: float,
        lease_secs: float,
    ) -> GpuLockLease:
        now_perf = time.perf_counter()
        lease = GpuLockLease(
            token=uuid.uuid4().hex,
            service_name=service_name,
            path=path,
            method=method,
            job_id=job_id,
            acquired_at_unix_secs=time.time(),
            acquired_at_perf_secs=now_perf,
            wait_ms=int((now_perf - wait_started_at) * 1000),
            lease_secs=lease_secs,
        )
        self._lease = lease
        return lease


def gpu_lock_holder_payload(lease: GpuLockLease) -> dict[str, Any]:
    return {
        "service": lease.service_name,
        "path": lease.path,
        "method": lease.method,
        "job_id": lease.job_id,
        "acquired_at_unix_secs": lease.acquired_at_unix_secs,
        "held_ms": int(max(0.0, time.perf_counter() - lease.acquired_at_perf_secs) * 1000),
        "wait_ms": lease.wait_ms,
        "lease_secs": lease.lease_secs,
    }


def describe_gpu_lock_holder(lease: GpuLockLease | None) -> str:
    if lease is None:
        return "<none>"
    payload = gpu_lock_holder_payload(lease)
    job_part = f" job_id={payload['job_id']}" if payload["job_id"] else ""
    return (
        f"service={payload['service']} path={payload['path']} method={payload['method']}"
        f"{job_part} held_ms={payload['held_ms']} lease_secs={payload['lease_secs']}"
    )


def upstream_base_url(name: str, default_host: str, default_port: int) -> str:
    configured = os.environ.get(name, "").strip()
    if configured:
        return configured.rstrip("/")
    return f"http://{default_host}:{default_port}"


def llama_server_upstream_url() -> str:
    # The same variables image_extract uses to find its llama-server, so the
    # combined launcher needs no extra configuration.
    for name in ("GPU_LLM_UPSTREAM_URL", "IMAGE_TAGGING_LLAMA_SERVER_URL"):
        configured = os.environ.get(name, "").strip()
        if configured:
            return configured.rstrip("/")
    host = os.environ.get("IMAGE_TAGGING_LLAMA_HOST", "").strip() or "127.0.0.1"
    port = os.environ.get("IMAGE_TAGGING_LLAMA_PORT", "").strip() or "18080"
    return f"http://{host}:{port}"


def service_registry() -> dict[str, ServiceProxy]:
    external = os.environ.get("IMAGE_TAGGING_MANAGE_LLAMA_SERVER") == "0"
    services = [
        ServiceProxy(
            service_name="image_extract",
            public_paths=("/image-extract", "/image-extract-caption-only", "/pdf-extract-caption-only"),
            upstream_base_url=upstream_base_url(
                "GPU_IMAGE_EXTRACT_UPSTREAM_URL",
                "127.0.0.1",
                8788,
            ),
        ),
        ServiceProxy(
            service_name="pdf_extract",
            public_paths=("/pdf-extract", "/pdf-extract-native"),
            upstream_base_url=upstream_base_url(
                "GPU_PDF_EXTRACT_UPSTREAM_URL",
                "127.0.0.1",
                8790,
            ),
            upstream_read_write_timeout_secs=PDF_EXTRACT_UPSTREAM_READ_WRITE_TIMEOUT_SECS,
        ),
        # Infumap chat, served by the same model server as image_extract.
        # Chat bypasses the global lock: a PDF conversion can hold it for hours,
        # and the model is resident anyway, so chat only competes for compute.
        # llama-server queues chat behind image tagging on its single slot.
        ServiceProxy(
            service_name=LLM_SERVICE_NAME,
            public_paths=(f"{LLM_PUBLIC_BASE_PATH}/chat/completions",),
            upstream_base_url=llama_server_upstream_url(),
            upstream_path_overrides={f"{LLM_PUBLIC_BASE_PATH}/chat/completions": "/v1/chat/completions"},
            health_paths=("/health", "/v1/models") if external else ("/health",),
            uses_global_gpu_lock=False,
        ),
    ]
    return {service.service_name: service for service in services}


SERVICES = service_registry()


def gpu_tools_endpoints() -> list[dict[str, Any]]:
    return [
        {
            "id": "image_extract",
            "method": "POST",
            "path": "/image-extract",
            "service": "image_extract",
            "description": "Extract image captions, tags, OCR snippets, document confidence, face counts, and image embeddings.",
        },
        {
            "id": "image_extract_caption_only",
            "method": "POST",
            "path": "/image-extract-caption-only",
            "service": "image_extract",
            "description": "Extract only a detailed visual caption from an image.",
        },
        {
            "id": "pdf_extract_caption_only",
            "method": "POST",
            "path": "/pdf-extract-caption-only",
            "service": "image_extract",
            "description": "Render the first page of a PDF and extract only a detailed visual caption.",
        },
        {
            "id": "pdf_extract",
            "method": "POST",
            "path": "/pdf-extract",
            "service": "pdf_extract",
            "description": "Extract Markdown text from an uploaded PDF.",
        },
        {
            "id": "pdf_extract_native",
            "policy": "native_only",
            "policy_version": 1,
            "request_deadline_header": PDF_REQUEST_DEADLINE_HEADER,
            "method": "POST",
            "path": "/pdf-extract-native",
            "service": "pdf_extract",
            "description": "Extract complete native PDF text as Markdown without OCR; reject unreadable text.",
        },
        {
            "id": "chat",
            "method": "POST",
            "path": LLM_PUBLIC_BASE_PATH,
            "service": LLM_SERVICE_NAME,
            "description": (
                "Base URL of an OpenAI-compatible Chat Completions API (chat/completions and models) "
                "served by the image extraction model."
            ),
        },
        {
            "id": "pdf_extract_jobs",
            "method": "POST",
            "path": "/pdf-extract/jobs",
            "service": "pdf_extract",
            "description": "Submit an asynchronous PDF text extraction job managed by the gateway.",
        },
    ]


def strip_hop_by_hop_headers(headers: httpx.Headers | dict[str, str]) -> dict[str, str]:
    filtered: dict[str, str] = {}
    for key, value in headers.items():
        if key.lower() in HOP_BY_HOP_HEADERS:
            continue
        filtered[key] = value
    return filtered


def forwarded_headers(request: Request) -> dict[str, str]:
    headers = strip_hop_by_hop_headers(request.headers)
    client_host = request.client.host if request.client else ""
    existing_forwarded_for = headers.get("x-forwarded-for", "").strip()
    if existing_forwarded_for and client_host:
        headers["x-forwarded-for"] = f"{existing_forwarded_for}, {client_host}"
    elif client_host:
        headers["x-forwarded-for"] = client_host
    headers["x-forwarded-host"] = request.headers.get("host", "")
    headers["x-forwarded-proto"] = request.url.scheme
    return headers


def build_upstream_url(service: ServiceProxy, request_path: str, query: str) -> str:
    url = service.upstream_base_url + service.upstream_path_for(request_path)
    if query:
        return f"{url}?{query}"
    return url


def should_buffer_request_body_before_gpu_lock(service: ServiceProxy, request_path: str, method: str) -> bool:
    return (
        service.service_name == "image_extract"
        and request_path in {"/image-extract", "/image-extract-caption-only", "/pdf-extract-caption-only"}
        and method.upper() in {"POST", "PUT", "PATCH"}
    )


async def maybe_buffer_request_body_before_gpu_lock(
    request: Request,
    service: ServiceProxy,
    request_path: str,
) -> bytes | None:
    if not should_buffer_request_body_before_gpu_lock(service, request_path, request.method):
        return None

    try:
        body = await request.body()
    except ClientDisconnect as exc:
        LOGGER.info(
            "GPU gateway client disconnected while buffering request body before global lock: service=%s path=%s method=%s",
            service.service_name,
            request_path,
            request.method,
        )
        raise HTTPException(status_code=499, detail="Client disconnected while uploading request body.") from exc

    LOGGER.info(
        "GPU gateway buffered request body before global lock: service=%s path=%s method=%s bytes=%d",
        service.service_name,
        request_path,
        request.method,
        len(body),
    )
    return body


def upstream_timeout(read_write_timeout_secs: float) -> httpx.Timeout:
    return httpx.Timeout(connect=10.0, read=read_write_timeout_secs, write=read_write_timeout_secs, pool=60.0)


@asynccontextmanager
async def lifespan(app: FastAPI):
    client = httpx.AsyncClient(timeout=upstream_timeout(DEFAULT_UPSTREAM_READ_WRITE_TIMEOUT_SECS), follow_redirects=False)
    long_client = httpx.AsyncClient(
        timeout=upstream_timeout(PDF_EXTRACT_UPSTREAM_READ_WRITE_TIMEOUT_SECS),
        follow_redirects=False,
    )
    app.state.http_client = client
    app.state.long_http_client = long_client
    app.state.gpu_lock = GlobalGpuLock()
    app.state.reconstruction = ReconstructionJobs(
        client, app.state.gpu_lock, SERVICES["pdf_extract"].upstream_base_url, global_gpu_lock_wait_timeout_secs(),
    )
    app.state.native_pdf_tasks = set()
    app.state.native_pdf_slots = asyncio.Semaphore(2)
    app.state.pdf_extract_jobs = {}
    app.state.pdf_extract_job_keys = {}
    app.state.pdf_extract_jobs_lock = asyncio.Lock()
    try:
        yield
    finally:
        await app.state.reconstruction.close()
        native_tasks = list(app.state.native_pdf_tasks)
        for task in native_tasks:
            task.cancel()
        await asyncio.gather(*native_tasks, return_exceptions=True)
        app.state.http_client = None
        app.state.long_http_client = None
        app.state.gpu_lock = None
        app.state.pdf_extract_jobs = None
        app.state.pdf_extract_job_keys = None
        app.state.pdf_extract_jobs_lock = None
        await client.aclose()
        await long_client.aclose()


app = FastAPI(
    title="Infumap GPU Gateway",
    version="0.1.0",
    lifespan=lifespan,
)


def proxy_client(request: Request) -> httpx.AsyncClient:
    client = getattr(request.app.state, "http_client", None)
    if client is None:
        raise RuntimeError("Gateway HTTP client is not initialized.")
    return client


def proxy_client_for_service(request: Request, service: ServiceProxy) -> httpx.AsyncClient:
    if service.upstream_read_write_timeout_secs <= DEFAULT_UPSTREAM_READ_WRITE_TIMEOUT_SECS:
        return proxy_client(request)

    client = getattr(request.app.state, "long_http_client", None)
    if client is None:
        raise RuntimeError("Gateway long-timeout HTTP client is not initialized.")
    return client


def gpu_lock(request: Request) -> GlobalGpuLock:
    lock = getattr(request.app.state, "gpu_lock", None)
    if lock is None:
        raise RuntimeError("Gateway GPU lock is not initialized.")
    return lock


def pdf_extract_jobs(request: Request) -> dict[str, PdfExtractJob]:
    jobs = getattr(request.app.state, "pdf_extract_jobs", None)
    if jobs is None:
        raise RuntimeError("Gateway PDF extraction job registry is not initialized.")
    return jobs


def pdf_extract_job_keys(request: Request) -> dict[str, str]:
    job_keys = getattr(request.app.state, "pdf_extract_job_keys", None)
    if job_keys is None:
        raise RuntimeError("Gateway PDF extraction job key registry is not initialized.")
    return job_keys


def pdf_extract_jobs_lock(request: Request) -> asyncio.Lock:
    lock = getattr(request.app.state, "pdf_extract_jobs_lock", None)
    if lock is None:
        raise RuntimeError("Gateway PDF extraction job lock is not initialized.")
    return lock


def pdf_extract_job_status_payload(job: PdfExtractJob) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "job_id": job.job_id,
        "status": job.status,
        "created_at_unix_secs": job.created_at,
        "updated_at_unix_secs": job.updated_at,
        "conversion_timeout_secs": job.conversion_timeout_secs,
    }
    if job.wait_ms is not None:
        payload["wait_ms"] = job.wait_ms
    if job.http_status is not None:
        payload["http_status"] = job.http_status
    if job.error is not None:
        payload["error"] = job.error
    if job.status in {"succeeded", "failed"}:
        payload["result_path"] = f"/pdf-extract/jobs/{job.job_id}/result"
    return payload


async def cleanup_pdf_extract_jobs(request: Request) -> None:
    now = time.time()
    retention_secs = max(
        60.0,
        env_float("GPU_GATEWAY_PDF_EXTRACT_JOB_RESULT_RETENTION_SECS", PDF_EXTRACT_JOB_RESULT_RETENTION_SECS),
    )
    jobs = pdf_extract_jobs(request)
    job_keys = pdf_extract_job_keys(request)
    lock = pdf_extract_jobs_lock(request)
    async with lock:
        expired_job_ids = [
            job_id
            for job_id, job in jobs.items()
            if job.status in {"succeeded", "failed"} and now - job.updated_at > retention_secs
        ]
        for job_id in expired_job_ids:
            job = jobs.pop(job_id, None)
            if job and job.idempotency_key:
                job_keys.pop(job.idempotency_key, None)


async def update_pdf_extract_job(request: Request, job_id: str, **updates: Any) -> None:
    lock = pdf_extract_jobs_lock(request)
    async with lock:
        job = pdf_extract_jobs(request).get(job_id)
        if job is None:
            return
        for key, value in updates.items():
            setattr(job, key, value)
        job.updated_at = time.time()


async def run_pdf_extract_job(request: Request, job_id: str) -> None:
    service = SERVICES["pdf_extract"]
    lock = gpu_lock(request)
    client = proxy_client_for_service(request, service)
    async with pdf_extract_jobs_lock(request):
        job = pdf_extract_jobs(request).get(job_id)
        if job is None:
            return
        request_body = job.request_body
        request_headers = job.request_headers
        conversion_timeout_secs = job.conversion_timeout_secs

    wait_started_at = time.perf_counter()
    lock_lease: GpuLockLease | None = None
    try:
        if lock.locked():
            LOGGER.info(
                "GPU gateway async PDF job waiting for global lock: job_id=%s path=/pdf-extract holder=%s",
                job_id,
                describe_gpu_lock_holder(lock.holder()),
            )
        try:
            lock_lease = await lock.acquire(
                service_name=service.service_name,
                path="/pdf-extract",
                method="POST",
                job_id=job_id,
                timeout_secs=global_gpu_lock_wait_timeout_secs(),
                lease_secs=pdf_conversion_lease_secs(conversion_timeout_secs),
            )
        except GpuLockWaitTimeoutError as exc:
            wait_ms = exc.wait_ms
            await update_pdf_extract_job(
                request,
                job_id,
                status="failed",
                wait_ms=wait_ms,
                http_status=503,
                error=(
                    f"GPU gateway global lock was busy for {wait_ms} ms while waiting for async PDF extraction. "
                    f"Current holder: {describe_gpu_lock_holder(exc.holder)}."
                ),
                request_body=b"",
            )
            return

        wait_ms = int((time.perf_counter() - wait_started_at) * 1000)
        await update_pdf_extract_job(request, job_id, status="running", wait_ms=wait_ms)
        LOGGER.info(
            "GPU gateway running async PDF extraction job: job_id=%s wait_ms=%d conversion_timeout_secs=%g",
            job_id,
            wait_ms,
            conversion_timeout_secs,
        )
        upstream_url = service.upstream_base_url + service.upstream_path_for("/pdf-extract")
        upstream_response = await client.post(
            upstream_url,
            headers=request_headers,
            content=request_body,
            timeout=upstream_timeout(
                max(pdf_extract_job_upstream_timeout_secs(), pdf_conversion_lease_secs(conversion_timeout_secs))
            ),
        )
        response_body = upstream_response.content
        await update_pdf_extract_job(
            request,
            job_id,
            status="succeeded" if upstream_response.is_success else "failed",
            http_status=upstream_response.status_code,
            response_body=response_body,
            response_headers=strip_hop_by_hop_headers(upstream_response.headers),
            request_body=b"",
        )
        LOGGER.info(
            "GPU gateway finished async PDF extraction job: job_id=%s status=%s upstream_status=%d bytes=%d",
            job_id,
            "succeeded" if upstream_response.is_success else "failed",
            upstream_response.status_code,
            len(response_body),
        )
    except httpx.HTTPError as exc:
        await update_pdf_extract_job(
            request,
            job_id,
            status="failed",
            http_status=503,
            error=f"Upstream GPU service 'pdf_extract' is unavailable: {exc}",
            request_body=b"",
        )
    except Exception as exc:
        LOGGER.exception("GPU gateway async PDF extraction job failed unexpectedly: job_id=%s", job_id)
        await update_pdf_extract_job(
            request,
            job_id,
            status="failed",
            http_status=500,
            error=str(exc),
            request_body=b"",
        )
    finally:
        if lock_lease is not None:
            if await lock.release(lock_lease):
                LOGGER.info("GPU gateway released global lock: service=pdf_extract path=/pdf-extract job_id=%s", job_id)
            else:
                LOGGER.warning(
                    "GPU gateway async PDF job finished after its global lock lease was no longer current: %s",
                    describe_gpu_lock_holder(lock_lease),
                )


async def health_probe(client: httpx.AsyncClient, service: ServiceProxy) -> dict[str, Any]:
    first_error: str | None = None
    response: httpx.Response | None = None
    response_health_url = ""
    health_url = ""

    for health_path in service.health_paths:
        # DwarfStar4 has no /health. A loading or failed llama-server can
        # still list models, so only try the catalog for a missing route.
        if health_path == "/v1/models" and (response is None or response.status_code != 404):
            break
        health_url = f"{service.upstream_base_url}{health_path}"
        try:
            candidate = await client.get(health_url)
        except httpx.HTTPError as exc:
            if first_error is None:
                first_error = str(exc)
            continue

        if candidate.is_success:
            response = candidate
            response_health_url = health_url
            break
        if response is None:
            response = candidate
            response_health_url = health_url

    if response is None:
        return {
            "ok": False,
            "paths": list(service.public_paths),
            "upstream": service.upstream_base_url,
            "health_url": health_url,
            "status_code": None,
            "detail": first_error or "No health endpoint could be reached.",
        }

    try:
        detail: Any = response.json()
    except ValueError:
        detail = response.text

    payload_ok = True
    if response_health_url == service.upstream_base_url + "/v1/models":
        models = detail.get("data") if isinstance(detail, dict) else None
        payload_ok = isinstance(models, list) and any(
            isinstance(m, dict) and m.get("owned_by") == "ds4.c" and isinstance(m.get("id"), str) and m["id"].strip()
            for m in models
        )
        detail = {"ok": response.is_success and payload_ok}
    elif isinstance(detail, dict) and "ok" in detail:
        payload_ok = bool(detail["ok"])

    return {
        "ok": response.is_success and payload_ok,
        "paths": list(service.public_paths),
        "upstream": service.upstream_base_url,
        "health_url": response_health_url,
        "status_code": response.status_code,
        "detail": detail,
    }


@app.get("/")
async def root(request: Request) -> dict[str, Any]:
    lock = gpu_lock(request)
    return {
        "service": "infumap-gpu-gateway",
        "docs": "/docs",
        "health": "/healthz",
        "gpu_tools": "/gpu-tools",
        "pdf_extract_jobs": "/pdf-extract/jobs",
        "global_gpu_lock": lock.snapshot(),
        "services": {
            name: {
                "paths": list(service.public_paths),
                "upstream": service.upstream_base_url,
                "upstream_read_write_timeout_secs": service.upstream_read_write_timeout_secs,
                "uses_global_gpu_lock": service.uses_global_gpu_lock,
            }
            for name, service in SERVICES.items()
        },
    }


app.include_router(reconstruction_router)


@app.get("/gpu-tools")
async def gpu_tools(request: Request) -> dict[str, Any]:
    endpoints = gpu_tools_endpoints()
    if capability := await request.app.state.reconstruction.capability():
        endpoints.append(capability)
    return {
        "schema_version": 1,
        "service": "infumap-gpu-gateway",
        "endpoints": endpoints,
    }


@app.get("/healthz")
async def healthz(request: Request) -> JSONResponse:
    client = proxy_client(request)
    lock = gpu_lock(request)
    service_statuses: dict[str, Any] = {}
    overall_ok = True
    for name, service in SERVICES.items():
        status = await health_probe(client, service)
        service_statuses[name] = status
        overall_ok = overall_ok and bool(status["ok"])

    return JSONResponse(
        status_code=200 if overall_ok else 503,
        content={
            "ok": overall_ok,
            "global_gpu_lock": lock.snapshot(),
            "services": service_statuses,
        },
    )


def llm_properties(response: httpx.Response | None) -> dict[str, Any]:
    if response is None or not response.is_success:
        return {}
    try:
        props = response.json()
    except ValueError:
        return {}
    return props if isinstance(props, dict) else {}


def llm_reasoning_efforts(props: dict[str, Any]) -> list[str]:
    # A template can accept an effort while ignoring it. Only advertise levels
    # llama.cpp found to render distinctly, never infer them from a model alias.
    caps = props.get("chat_template_caps")
    if not isinstance(caps, dict):
        return []
    levels = caps.get("reasoning_effort_levels")
    rejected = caps.get("reasoning_effort_rejected", [])
    if not isinstance(levels, list) or not isinstance(rejected, list):
        return []
    efforts = []
    for level in levels:
        if not isinstance(level, str) or level in rejected:
            continue
        effort = "none" if level == "off" else level
        if effort in ("none", "minimal", "low", "medium", "high", "xhigh", "max") and effort not in efforts:
            efforts.append(effort)
    return efforts


@app.get(f"{LLM_PUBLIC_BASE_PATH}/models")
async def llm_models(request: Request) -> JSONResponse:
    """The shared server's model list with the context it actually allocated.

    llama-server's own /v1/models reports only the context the model was trained
    with (262k for Qwen3.5), not the -c it was started with, which Infumap uses
    to warn before a draft exceeds the context window.
    """
    service = SERVICES[LLM_SERVICE_NAME]
    client = proxy_client(request)
    timeout = upstream_timeout(LLM_MODELS_REQUEST_TIMEOUT_SECS)
    models_result, props_result = await asyncio.gather(
        client.get(f"{service.upstream_base_url}/v1/models", timeout=timeout),
        client.get(f"{service.upstream_base_url}/props", timeout=timeout),
        return_exceptions=True,
    )
    if isinstance(models_result, BaseException):
        raise HTTPException(
            status_code=503,
            detail=f"Upstream GPU service '{LLM_SERVICE_NAME}' is unavailable: {models_result}",
        )
    if not models_result.is_success:
        raise HTTPException(
            status_code=503,
            detail=f"Upstream GPU service '{LLM_SERVICE_NAME}' returned HTTP {models_result.status_code} for its models.",
        )
    try:
        upstream_models = models_result.json().get("data")
    except (ValueError, AttributeError):
        upstream_models = None
    if not isinstance(upstream_models, list):
        raise HTTPException(status_code=502, detail="llama-server returned an invalid model list.")
    props = llm_properties(None if isinstance(props_result, BaseException) else props_result)
    settings = props.get("default_generation_settings")
    context_tokens = settings.get("n_ctx") if isinstance(settings, dict) else None
    params = settings.get("params") if isinstance(settings, dict) else None
    # Forward only displayable sampling defaults. Other settings may contain
    # template data or internal configuration.
    defaults = {
        key: params[key]
        for key in ("temperature", "top_p", "top_k", "min_p", "repeat_penalty", "presence_penalty", "frequency_penalty")
        if isinstance(params, dict) and type(params.get(key)) in (int, float) and math.isfinite(params[key])
    }
    if type(context_tokens) is not int or context_tokens <= 0:
        context_tokens = None
    # /props describes one loaded template. A router's model list can contain unrelated models.
    efforts = llm_reasoning_efforts(props) if len(upstream_models) == 1 else []
    models: list[dict[str, Any]] = []
    for upstream_model in upstream_models:
        model_id = upstream_model.get("id") if isinstance(upstream_model, dict) else None
        if not isinstance(model_id, str) or not model_id.strip():
            continue
        model: dict[str, Any] = {"id": model_id, "object": "model", "owned_by": "infumap-gpu-tools"}
        allocated = context_tokens
        if allocated is None and upstream_model.get("owned_by") == "ds4.c":
            # DwarfStar4 reports the running engine's context directly.
            allocated = upstream_model.get("context_length")
        if type(allocated) is int and allocated > 0:
            model["context_length"] = allocated
        if upstream_model.get("owned_by") == "ds4.c":
            model["gpu_tools_adapter"] = "dwarfstar4"
            supported = upstream_model.get("supported_parameters")
            if isinstance(supported, list) and all(isinstance(key, str) for key in supported):
                model["supported_parameters"] = supported
            reasoning = upstream_model.get("reasoning")
            levels = reasoning.get("supported_efforts") if isinstance(reasoning, dict) else None
            if isinstance(levels, list) and all(isinstance(level, str) for level in levels):
                model["reasoning"] = {"supported_efforts": levels}
        elif len(upstream_models) == 1:
            if efforts:
                model["reasoning"] = {"supported_efforts": efforts}
            if defaults:
                model["generation_defaults"] = defaults
        models.append(model)
    return JSONResponse(content={"object": "list", "data": models})


@app.post("/pdf-extract/jobs")
async def submit_pdf_extract_job(request: Request) -> JSONResponse:
    await cleanup_pdf_extract_jobs(request)
    content_type = request.headers.get("content-type", "")
    if "multipart/form-data" not in content_type.lower():
        raise HTTPException(status_code=400, detail="Expected multipart/form-data.")
    conversion_timeout_secs = pdf_conversion_timeout_secs_for_request(request)

    request_body = await request.body()
    if not request_body:
        raise HTTPException(status_code=422, detail="Request body was empty.")

    idempotency_key = request.headers.get("idempotency-key") or request.headers.get("x-infumap-job-key")
    lock = pdf_extract_jobs_lock(request)
    async with lock:
        jobs = pdf_extract_jobs(request)
        job_keys = pdf_extract_job_keys(request)
        if idempotency_key:
            existing_job_id = job_keys.get(idempotency_key)
            existing_job = jobs.get(existing_job_id) if existing_job_id else None
            if existing_job is not None:
                if existing_job.status == "failed" and existing_job.http_status not in {413, 422}:
                    jobs.pop(existing_job.job_id, None)
                    job_keys.pop(idempotency_key, None)
                else:
                    return JSONResponse(
                        status_code=200 if existing_job.status in {"succeeded", "failed"} else 202,
                        content=pdf_extract_job_status_payload(existing_job),
                    )

        job_id = uuid.uuid4().hex
        now = time.time()
        job = PdfExtractJob(
            job_id=job_id,
            request_body=request_body,
            request_headers=with_pdf_conversion_timeout_header(forwarded_headers(request), conversion_timeout_secs),
            idempotency_key=idempotency_key,
            created_at=now,
            updated_at=now,
            conversion_timeout_secs=conversion_timeout_secs,
        )
        jobs[job_id] = job
        if idempotency_key:
            job_keys[idempotency_key] = job_id

    LOGGER.info(
        "GPU gateway accepted async PDF extraction job: job_id=%s bytes=%d idempotency_key=%s conversion_timeout_secs=%g",
        job_id,
        len(request_body),
        "<set>" if idempotency_key else "<unset>",
        conversion_timeout_secs,
    )
    asyncio.create_task(run_pdf_extract_job(request, job_id))
    return JSONResponse(status_code=202, content=pdf_extract_job_status_payload(job))


@app.get("/pdf-extract/jobs/{job_id}")
async def get_pdf_extract_job(request: Request, job_id: str) -> JSONResponse:
    async with pdf_extract_jobs_lock(request):
        job = pdf_extract_jobs(request).get(job_id)
        if job is None:
            raise HTTPException(status_code=404, detail=f"PDF extraction job '{job_id}' was not found.")
        payload = pdf_extract_job_status_payload(job)
    return JSONResponse(status_code=200, content=payload)


@app.get("/pdf-extract/jobs/{job_id}/result")
async def get_pdf_extract_job_result(request: Request, job_id: str) -> Response:
    async with pdf_extract_jobs_lock(request):
        job = pdf_extract_jobs(request).get(job_id)
        if job is None:
            raise HTTPException(status_code=404, detail=f"PDF extraction job '{job_id}' was not found.")
        if job.status not in {"succeeded", "failed"}:
            raise HTTPException(status_code=425, detail=f"PDF extraction job '{job_id}' is still {job.status}.")
        body = job.response_body
        headers = dict(job.response_headers or {})
        status_code = job.http_status or (200 if job.status == "succeeded" else 500)
        error = job.error

    if body is None:
        return JSONResponse(status_code=status_code, content={"detail": error or "PDF extraction job has no result body."})

    media_type = headers.pop("content-type", "application/json")
    headers.pop("content-length", None)
    headers.pop("content-encoding", None)
    return Response(content=body, status_code=status_code, headers=headers, media_type=media_type)


def match_service_for_path(request_path: str) -> ServiceProxy:
    for service in SERVICES.values():
        if request_path in service.public_paths:
            return service
    raise HTTPException(status_code=404, detail=f"No GPU service is mapped for path '{request_path}'.")


async def proxy_to_service(request: Request, service: ServiceProxy, request_path: str) -> Response:
    if request_path == "/pdf-extract-native" and request.headers.get(PDF_REQUEST_DEADLINE_HEADER) is not None:
        return await proxy_native_with_deadline(request, service)
    client = proxy_client_for_service(request, service)
    lock = gpu_lock(request) if service.uses_global_gpu_lock else None
    upstream_url = build_upstream_url(service, request_path, request.url.query)
    buffered_request_body = await maybe_buffer_request_body_before_gpu_lock(request, service, request_path)
    headers = forwarded_headers(request)
    lease_secs: float | None = None
    read_write_timeout_secs = service.upstream_read_write_timeout_secs
    if service.service_name == "pdf_extract" and request_path in {"/pdf-extract", "/pdf-extract-native"}:
        conversion_timeout_secs = pdf_conversion_timeout_secs_for_request(request)
        headers = with_pdf_conversion_timeout_header(headers, conversion_timeout_secs)
        lease_secs = pdf_conversion_lease_secs(conversion_timeout_secs)
        read_write_timeout_secs = max(read_write_timeout_secs, lease_secs)
    upstream_request = client.build_request(
        method=request.method,
        url=upstream_url,
        headers=headers,
        content=buffered_request_body if buffered_request_body is not None else request.stream(),
        timeout=upstream_timeout(read_write_timeout_secs),
    )
    wait_started_at = time.perf_counter()
    if lock is not None and lock.locked():
        LOGGER.info(
            "GPU gateway request waiting for global lock: service=%s path=%s method=%s holder=%s",
            service.service_name,
            request_path,
            request.method,
            describe_gpu_lock_holder(lock.holder()),
        )
    lock_lease: GpuLockLease | None = None
    upstream_response: httpx.Response | None = None
    try:
        if lock is not None:
            try:
                lock_lease = await lock.acquire(
                    service_name=service.service_name,
                    path=request_path,
                    method=request.method,
                    job_id=None,
                    timeout_secs=global_gpu_lock_wait_timeout_secs(),
                    lease_secs=lease_secs,
                )
            except GpuLockWaitTimeoutError as exc:
                wait_ms = exc.wait_ms
                raise HTTPException(
                    status_code=503,
                    detail=(
                        f"GPU gateway global lock was busy for {wait_ms} ms while waiting for "
                        f"'{service.service_name}'. Current holder: {describe_gpu_lock_holder(exc.holder)}. "
                        "Try again later."
                    ),
                ) from exc
        wait_ms = int((time.perf_counter() - wait_started_at) * 1000)
        LOGGER.info(
            "GPU gateway forwarding request: service=%s path=%s method=%s wait_ms=%d global_lock=%s",
            service.service_name,
            request_path,
            request.method,
            wait_ms,
            "on" if lock is not None else "off",
        )
        upstream_response = await client.send(upstream_request, stream=True)
        response = StreamingResponse(
            stream_upstream_response_and_release_lock(
                upstream_response,
                lock,
                lock_lease,
                service.service_name,
                request_path,
            ),
            status_code=upstream_response.status_code,
            headers=strip_hop_by_hop_headers(upstream_response.headers),
        )
        lock_lease = None
        return response
    except httpx.HTTPError as exc:
        raise HTTPException(
            status_code=503,
            detail=f"Upstream GPU service '{service.service_name}' is unavailable: {exc}",
        ) from exc
    finally:
        if lock_lease is not None:
            if upstream_response is not None:
                await upstream_response.aclose()
            if lock is not None:
                if await lock.release(lock_lease):
                    LOGGER.info("GPU gateway released global lock: service=%s path=%s", service.service_name, request_path)
                else:
                    LOGGER.warning(
                        "GPU gateway request finished after its global lock lease was no longer current: %s",
                        describe_gpu_lock_holder(lock_lease),
                    )


def native_deadline(request: Request) -> float:
    try:
        remaining = float(request.headers[PDF_REQUEST_DEADLINE_HEADER]) / 1000.0 - time.time()
    except (KeyError, ValueError):
        remaining = math.nan
    if not math.isfinite(remaining) or remaining > 86400:
        raise HTTPException(status_code=400, detail="Invalid native PDF request deadline.")
    if remaining <= 0:
        raise HTTPException(status_code=408, detail="Native PDF request deadline expired.")
    return time.monotonic() + remaining


def native_remaining(deadline: float) -> float:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise HTTPException(status_code=408, detail="Native PDF request deadline expired before dispatch.")
    return remaining


async def proxy_native_with_deadline(request: Request, service: ServiceProxy) -> Response:
    if request.method != "POST":
        raise HTTPException(status_code=405, detail="Native PDF extraction requires POST.")
    deadline = native_deadline(request)
    conversion_limit = pdf_conversion_timeout_secs_for_request(request)
    slots = request.app.state.native_pdf_slots
    try:
        await asyncio.wait_for(slots.acquire(), timeout=min(0.1, native_remaining(deadline)))
    except asyncio.TimeoutError as exc:
        raise HTTPException(status_code=503, detail="Native PDF gateway capacity is busy; retry later.") from exc
    body = bytearray()

    async def read_native_upload() -> None:
        async for chunk in request.stream():
            if len(body) + len(chunk) > 129 * 1024 * 1024:
                raise HTTPException(status_code=413, detail="Native PDF multipart upload exceeds 129 MiB.")
            body.extend(chunk)

    try:
        await asyncio.wait_for(read_native_upload(), timeout=native_remaining(deadline))
    except asyncio.TimeoutError as exc:
        slots.release()
        raise HTTPException(status_code=408, detail="Native PDF upload deadline exceeded.") from exc
    except ClientDisconnect as exc:
        slots.release()
        raise HTTPException(status_code=499, detail="Native PDF client disconnected during upload.") from exc
    except BaseException:
        slots.release()
        raise

    async def forward_native() -> Response:
        lock = gpu_lock(request) if service.uses_global_gpu_lock else None
        lease = None

        async def locked_forward() -> Response:
            nonlocal lease
            # A gateway advertising deadline support must not silently
            # forward to an older native-only worker that ignores it.
            client = proxy_client_for_service(request, service)
            async with client.stream(
                "GET", service.upstream_base_url + "/gpu-tools",
                timeout=upstream_timeout(min(10, native_remaining(deadline))),
            ) as discovery_response:
                discovery_body = bytearray()
                async for chunk in discovery_response.aiter_bytes():
                    if len(discovery_body) + len(chunk) > 128 * 1024:
                        raise HTTPException(status_code=503, detail="Native PDF discovery response too large.")
                    discovery_body.extend(chunk)
                if discovery_response.status_code != 200:
                    raise HTTPException(status_code=503, detail="Native PDF upstream discovery unavailable.")
            try:
                discovery = json.loads(discovery_body)
                capability = next(
                    endpoint for endpoint in discovery["endpoints"] if endpoint["id"] == "pdf_extract_native"
                )
                supported = (
                    discovery["schema_version"] == 1
                    and capability.get("policy") == "native_only"
                    and capability.get("policy_version") == 1
                    and capability.get("request_deadline_header") == PDF_REQUEST_DEADLINE_HEADER
                    and capability.get("path") == "/pdf-extract-native"
                    and capability.get("method") == "POST"
                )
            except (ValueError, KeyError, TypeError, StopIteration):
                supported = False
            if not supported:
                raise HTTPException(status_code=503, detail="Update native PDF worker: required policy/deadline capability is missing.")
            if lock is not None:
                lease = await lock.acquire(
                    service_name=service.service_name, path="/pdf-extract-native", method="POST", job_id=None,
                    timeout_secs=min(global_gpu_lock_wait_timeout_secs(), native_remaining(deadline)),
                    lease_secs=native_remaining(deadline) + PDF_CONVERSION_LEASE_MARGIN_SECS,
                )
            if await request.is_disconnected():
                raise HTTPException(status_code=499, detail="Native PDF client disconnected before dispatch.")
            remaining = native_remaining(deadline)
            if remaining < 1:
                raise HTTPException(status_code=408, detail="Insufficient native PDF conversion time remaining.")
            headers = with_pdf_conversion_timeout_header(forwarded_headers(request), min(conversion_limit, remaining))
            client = proxy_client_for_service(request, service)
            url = build_upstream_url(service, "/pdf-extract-native", "")
            async with client.stream(
                "POST", url, headers=headers, content=bytes(body), timeout=upstream_timeout(remaining + 1),
            ) as upstream:
                result = bytearray()
                async for chunk in upstream.aiter_bytes():
                    if len(result) + len(chunk) > 32 * 1024 * 1024:
                        raise HTTPException(status_code=502, detail="Native PDF response exceeds 32 MiB.")
                    result.extend(chunk)
                response_headers = strip_hop_by_hop_headers(upstream.headers)
                response_headers.pop("content-encoding", None)
                response_headers.pop("content-length", None)
                return Response(bytes(result), status_code=upstream.status_code, headers=response_headers)
        try:
            return await asyncio.wait_for(locked_forward(), timeout=native_remaining(deadline) + 1.0)
        except (asyncio.TimeoutError, GpuLockWaitTimeoutError) as exc:
            raise HTTPException(status_code=408, detail="Native PDF queue/conversion deadline exceeded.") from exc
        except httpx.HTTPError as exc:
            raise HTTPException(status_code=503, detail="Native PDF service unavailable.") from exc
        finally:
            if lock is not None and lease is not None:
                await lock.release(lease)

    # Track the bounded synchronous operation independently of HTTP disconnect.
    # It keeps the global GPU lease while the worker finishes within its expiry.
    task = asyncio.create_task(forward_native())
    tasks = request.app.state.native_pdf_tasks
    tasks.add(task)

    def finished(completed):
        slots.release()
        tasks.discard(completed)
        if not completed.cancelled():
            completed.exception()

    task.add_done_callback(finished)
    return await asyncio.shield(task)


async def stream_upstream_response_and_release_lock(
    upstream_response: httpx.Response,
    lock: GlobalGpuLock | None,
    lock_lease: GpuLockLease | None,
    service_name: str,
    request_path: str,
) -> AsyncIterator[bytes]:
    try:
        async for chunk in upstream_response.aiter_raw():
            yield chunk
    finally:
        try:
            await upstream_response.aclose()
        finally:
            if lock is not None and lock_lease is not None:
                if await lock.release(lock_lease):
                    LOGGER.info("GPU gateway released global lock: service=%s path=%s", service_name, request_path)
                else:
                    LOGGER.warning(
                        "GPU gateway response stream finished after its global lock lease was no longer current: %s",
                        describe_gpu_lock_holder(lock_lease),
                    )


@app.api_route(
    "/{full_path:path}",
    methods=["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "HEAD"],
)
async def proxy_service_subpath(request: Request, full_path: str) -> StreamingResponse:
    request_path = "/" + full_path.strip("/")
    service = match_service_for_path(request_path)
    return await proxy_to_service(request, service, request_path)

# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Run with tools/gpu/pdf_extract/.venv/bin/python tools/gpu/test_pdf_reasoning.py."""

import asyncio
import io
import json
import sys
import time
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, patch

import httpx
from PIL import Image

root = Path(__file__).resolve().parent
sys.path[:0] = [str(root), str(root / "gateway"), str(root / "pdf_extract")]
from gateway import app as gateway
from pdf_extract import app as pdf
from page_sources import JOB_PROTOCOL, PROMPT_VERSION, VisionBackend
from page_debug import PageDebug
from page_text import TextHint
from page_vision import transcribe


class PdfReasoningTests(unittest.IsolatedAsyncioTestCase):
    async def test_effort_is_part_of_job_identity_and_reaches_the_worker(self):
        # A blank PDF exercises the real page subprocess without running a model.
        data = io.BytesIO()
        Image.new("RGB", (64, 64), "white").save(data, format="PDF")
        sources = pdf.PageSources()
        self.addAsyncCleanup(sources.close)
        self.enterContext(patch.dict(pdf.APP_STATE, page_sources=sources))
        self.enterContext(patch.object(pdf, "CONVERT_SEMAPHORE", asyncio.Semaphore(1)))
        self.enterContext(patch("page_sources.available_model", return_value=VisionBackend("vision", "model-id")))
        stack = httpx.ASGITransport(app=pdf.app)
        worker = await self.enterAsyncContext(httpx.AsyncClient(transport=stack))
        lock = AsyncMock()
        lock.acquire.return_value.wait_ms = 0
        jobs = gateway.ReconstructionJobs(worker, lock, "http://worker", 5)
        self.addAsyncCleanup(jobs.close)
        self.enterContext(patch.object(gateway.app.state, "reconstruction", jobs, create=True))
        user = await self.enterAsyncContext(httpx.AsyncClient(transport=httpx.ASGITransport(app=gateway.app)))

        async def submit(effort, key, token=""):
            return await user.post(
                "http://gateway/pdf-reconstruct/jobs", files={"file": ("page.pdf", data.getvalue())},
                params={"prompt_version": PROMPT_VERSION, "job_protocol": JOB_PROTOCOL,
                        "reasoning_effort": effort, "resume_token": token},
                headers={"Idempotency-Key": key, "X-PDF-Saved-Pages": "1" if token else ""},
            )

        self.assertEqual((await submit("invalid", "bad")).status_code, 400)
        low = (await submit("low", "first")).raise_for_status().json()
        self.assertEqual((await submit("high", "first")).status_code, 409)
        high = (await submit("high", "second", low["resume_token"])).raise_for_status().json()
        self.assertNotEqual(low["resume_token"], high["resume_token"])
        self.assertEqual(high["resumed_pages"], [])
        for response, effort in ((low, "low"), (high, "high")):
            job = jobs.find(response["job_id"])
            await job.task
            self.assertEqual(job.status, "succeeded", job.error)
            self.assertEqual(json.loads(job.pages[1])["metadata"]["reasoning_effort"], effort)

    def test_effort_on_transcription_and_reread(self):
        calls = []

        def respond(request):
            payload = json.loads(request.content)
            self.assertEqual(payload["reasoning_effort"], "high")
            self.assertIs(payload["chat_template_kwargs"]["enable_thinking"], True)
            result = {"status": "incomplete"} if len(calls) == 1 else {"status": "complete", "markdown": "Text"}
            return httpx.Response(200, json={
                "choices": [{"finish_reason": "stop", "message": {"content": json.dumps(result)}}],
            })

        client = httpx.Client(base_url="http://model", transport=httpx.MockTransport(respond))
        with patch("httpx.Client", return_value=client), patch("page_vision.REASONING_EFFORT", "high"):
            transcribe(1, "data:,", time.monotonic() + 30, calls, PageDebug(), text_hint=TextHint(), expected_model="vision")
        self.assertEqual([call["reasoning_effort"] for call in calls], ["high", "high"])


if __name__ == "__main__":
    unittest.main()

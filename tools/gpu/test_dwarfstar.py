# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Run with tools/gpu/pdf_extract/.venv/bin/python tools/gpu/test_dwarfstar.py."""

import json
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

import httpx

# Each service normally starts with its own directory on the import path.
root = Path(__file__).resolve().parent
sys.path[:0] = [str(root), str(root / "gateway"), str(root / "pdf_extract")]
from gateway import app as gateway
from pdf_extract import app as pdf


class DwarfStarTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        env = patch.dict(os.environ, IMAGE_TAGGING_MANAGE_LLAMA_SERVER="0", IMAGE_TAGGING_LLAMA_MODEL_NAME="")
        env.start()
        self.addCleanup(env.stop)
        self.model = {
            "id": "deepseek-v4.1-flash", "owned_by": "ds4.c", "context_length": 100000,
            "architecture": {"input_modalities": ["text", "image"]},
        }
        self.models = [self.model]
        self.props = httpx.Response(404)
        self.health = httpx.Response(404)

    def backend(self, request):
        self.assertEqual(request.method, "GET")
        return {
            "/props": self.props,
            "/health": self.health,
            "/v1/models": httpx.Response(200, json={"data": self.models}),
        }[request.url.path]

    async def capability(self):
        client = httpx.Client(base_url="http://model", transport=httpx.MockTransport(self.backend))
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=pdf.app)) as worker:
            jobs = gateway.ReconstructionJobs(worker, None, "http://worker", 5)
            try:
                with patch("httpx.Client", return_value=client):
                    return await jobs.capability()
            finally:
                await jobs.close()

    async def test_reconstruction_requires_image_on_selected_model(self):
        capability = await self.capability()
        self.assertEqual(capability["id"], "pdf_reconstruct_jobs")
        self.assertEqual(capability["model"], self.model["id"])
        self.model["owned_by"] = "other"
        self.assertIsNone(await self.capability())
        self.model["owned_by"] = "ds4.c"
        self.models.append({**self.model, "id": "other", "architecture": {"input_modalities": ["text", "image"]}})
        self.assertIsNone(await self.capability())
        os.environ["IMAGE_TAGGING_LLAMA_MODEL_NAME"] = self.model["id"]
        self.assertEqual(await self.capability(), capability)
        for inputs in (["text"], None, "image"):
            with self.subTest(inputs=inputs):
                self.model["architecture"]["input_modalities"] = inputs
                self.assertIsNone(await self.capability())

    async def test_llama_readiness_still_required(self):
        os.environ["IMAGE_TAGGING_MANAGE_LLAMA_SERVER"] = "1"
        self.assertIsNone(await self.capability())
        os.environ["IMAGE_TAGGING_MANAGE_LLAMA_SERVER"] = "0"
        self.props = httpx.Response(200, json={"modalities": {"vision": False}})
        self.assertIsNone(await self.capability())
        self.props = httpx.Response(200, json={"modalities": {"vision": True}})
        self.health = httpx.Response(503)
        self.assertIsNone(await self.capability())
        self.health = httpx.Response(200)
        self.assertEqual((await self.capability())["model"], self.model["id"])

    async def test_gateway_health_and_context(self):
        service = gateway.service_registry()["llm"]
        async with httpx.AsyncClient(transport=httpx.MockTransport(self.backend)) as client:
            self.assertTrue((await gateway.health_probe(client, service))["ok"])
            with patch.object(gateway, "proxy_client", return_value=client):
                response = await gateway.llm_models(None)
                self.assertEqual(json.loads(response.body)["data"][0]["context_length"], 100000)
            self.health = httpx.Response(503)
            self.assertFalse((await gateway.health_probe(client, service))["ok"])
            self.health = httpx.Response(404)
            self.models.clear()
            self.assertFalse((await gateway.health_probe(client, service))["ok"])


if __name__ == "__main__":
    unittest.main()

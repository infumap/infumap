# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later

"""Exercise the gateway's chat catalog without starting a GPU or model server."""

import unittest
from unittest.mock import patch

import httpx

import app as gateway


class ModelCatalogTests(unittest.IsolatedAsyncioTestCase):
    async def models(self, props, *models):
        def upstream(request):
            if request.url.path == "/props":
                return props
            self.assertEqual(request.url.path, "/v1/models")
            return httpx.Response(200, json={"data": models})

        async with httpx.AsyncClient(transport=httpx.MockTransport(upstream)) as client:
            with patch.object(gateway, "proxy_client", return_value=client):
                async with httpx.AsyncClient(transport=httpx.ASGITransport(app=gateway.app)) as user:
                    response = await user.get("http://gateway/llm/v1/models")
                    return response.raise_for_status().json()["data"]

    async def test_reports_distinct_supported_levels_and_allocated_context(self):
        props = httpx.Response(200, json={
            "default_generation_settings": {"n_ctx": 65536, "params": {"min_p": 0.005, "secret": 10}},
            "chat_template_caps": {
                "reasoning_effort_levels": ["off", "none", "low", "medium", "high", "xhigh", "other", 12],
                "reasoning_effort_rejected": ["medium"],
            },
        })
        model, = await self.models(props, {"id": "shared-model"})
        self.assertEqual(model["context_length"], 65536)
        self.assertEqual(model["generation_defaults"], {"min_p": 0.005})
        self.assertEqual(model["reasoning"]["supported_efforts"], ["none", "low", "high", "xhigh"])

    async def test_no_effort_inferred_from_alias_or_missing_metadata(self):
        for response in (httpx.Response(404), httpx.Response(200, text="unavailable"),
                         httpx.Response(200, json={"chat_template_caps": {"reasoning_effort_levels": "high"}}),
                         httpx.Response(200, json={"chat_template_caps": {"reasoning_effort_levels": []}})):
            model, = await self.models(response, {"id": "Qwen4-35B-A3B"})
            self.assertNotIn("reasoning", model)

    async def test_dwarfstar_context_without_valid_props(self):
        for props in (httpx.Response(404), httpx.Response(200, json={"default_generation_settings": {"n_ctx": 0}})):
            model, = await self.models(props, {"id": "ds4", "owned_by": "ds4.c", "context_length": 100000})
            self.assertEqual(model["context_length"], 100000)
            self.assertNotIn("reasoning", model)

    async def test_dwarfstar_advertises_its_own_parameters(self):
        supported = ["tools", "temperature", "reasoning_effort"]
        model, = await self.models(httpx.Response(404), {
            "id": "shared", "owned_by": "ds4.c", "supported_parameters": supported,
        })
        self.assertEqual(model["gpu_tools_adapter"], "dwarfstar4")
        self.assertEqual(model["supported_parameters"], supported)
        self.assertNotIn("reasoning", model)

    async def test_dwarfstar_forwards_only_advertised_efforts(self):
        model, = await self.models(httpx.Response(404), {
            "id": "shared", "owned_by": "ds4.c",
            "reasoning": {"supported_efforts": ["low", "max"], "internal": "omitted"},
        })
        self.assertEqual(model["reasoning"], {"supported_efforts": ["low", "max"]})

    async def test_router_does_not_apply_one_templates_efforts_to_every_model(self):
        props = httpx.Response(200, json={"chat_template_caps": {"reasoning_effort_levels": ["low", "high"]}})
        models = await self.models(props, {"id": "one"}, {"id": "two"})
        self.assertEqual(len(models), 2)
        for model in models:
            self.assertNotIn("reasoning", model)


if __name__ == "__main__":
    unittest.main()

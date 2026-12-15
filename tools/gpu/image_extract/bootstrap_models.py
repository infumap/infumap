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

import argparse
import glob
import json
import os
import re
import sys
from pathlib import Path

import httpx
from huggingface_hub import constants, snapshot_download
from huggingface_hub.utils import build_hf_headers


def hub_auth_status() -> str:
    if constants.HF_HUB_OFFLINE:
        return "Offline mode. Skipping token verification."
    # Use the same implicit credentials as snapshot_download, including its
    # opt-out. A successful download of public weights cannot verify a token.
    headers = build_hf_headers()
    auth = headers.get("authorization")
    if not auth:
        if constants.HF_HUB_DISABLE_IMPLICIT_TOKEN:
            return "Anonymous download. HF_HUB_DISABLE_IMPLICIT_TOKEN disables automatic token use."
        return "Anonymous download. No Hugging Face token found."

    supplied = os.environ.get("HF_TOKEN", "").strip()
    source = "HF_TOKEN" if supplied and auth == f"Bearer {supplied}" else "Hub credential"
    response = httpx.get(f"{constants.ENDPOINT.rstrip('/')}/api/whoami-v2", headers=headers, timeout=5)
    if response.status_code == 200 and response.json().get("name"):
        return f"{source} verified."
    if response.status_code == 401:
        return f"{source} rejected (HTTP 401). Check or replace the token."
    return f"Could not verify {source} (HTTP {response.status_code}). Continuing with the configured download."


def model_parts(model: Path) -> tuple[str, list[Path]]:
    """Return the chat alias and the ordered files llama.cpp opens from shard one."""
    match = re.fullmatch(r"(.+)-(\d{5})-of-(\d{5})\.gguf", model.name)
    if not match:
        return model.stem, [model]
    name, part, count = match.groups()
    if not 1 <= int(part) <= int(count):
        raise ValueError(f"Invalid GGUF shard number in {model.name}")
    return name, [model.with_name(f"{name}-{index:05d}-of-{count}.gguf") for index in range(1, int(count) + 1)]


def resolve_model(model: Path, projector: Path, repo: str | None) -> dict[str, str]:
    alias, parts = model_parts(model)
    model_id = f"{repo}:{parts[0]}" if repo else f"local:{parts[0].name}"
    if repo:
        files = [*parts, projector]
        if any(path.is_absolute() or ".." in path.parts or not path.name for path in files):
            raise ValueError("Use repo-relative filenames or supply both local model and projector paths.")
        # stdout is the launcher's JSON protocol. Never log authentication
        # exceptions or response bodies, which may contain credentials.
        try:
            status = hub_auth_status()
        except Exception:
            status = "Could not verify the Hub token. Continuing with the configured download."
        print(f"Hugging Face: {status}", file=sys.stderr, flush=True)
        # One filtered snapshot pins the projector and all shards to the same commit.
        # Keep snapshot paths intact. Resolving cache symlinks loses the sibling shard names.
        root = Path(snapshot_download(repo_id=repo, allow_patterns=[glob.escape(str(path)) for path in files]))
        parts = [root / part for part in parts]
        projector = root / projector

    # A filtered snapshot can succeed even if a requested filename matched nothing.
    for path in [*parts, projector]:
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing or empty model file: {path}")
    return {
        "model_path": str(parts[0]),
        "mmproj_path": str(projector),
        "model_name": alias,
        "model_id": model_id,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Resolve the shared GGUF and projector locally or from Hugging Face.")
    parser.add_argument("--repo-id", help="Omit for local files.")
    parser.add_argument("--model-file", required=True)
    parser.add_argument("--mmproj-file", required=True)
    args = parser.parse_args()

    try:
        model = resolve_model(Path(args.model_file), Path(args.mmproj_file), args.repo_id)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    print(json.dumps(model))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

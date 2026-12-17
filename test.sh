#!/bin/bash
# Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail

cd "$(dirname "$0")"

cargo test --locked --manifest-path infusdk/Cargo.toml "$@"

# The server embeds the generated routes and assets even in a test build.
if [[ ! -f infumap/src/web/dist_handlers.rs || ! -f infumap/dist/index.html ]]; then
  ./web/build.sh --dev
fi

cargo test --locked --manifest-path infumap/Cargo.toml "$@"

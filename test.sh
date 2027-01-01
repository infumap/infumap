#!/bin/bash
# Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail

cd "$(dirname "$0")"

cargo test --locked --manifest-path infusdk/rust/Cargo.toml "$@"

# Cargo filters and test-runner flags don't translate to Blood.
if [[ $# -eq 0 ]]; then
  if command -v blood >/dev/null; then
    (cd infusdk/blood && blood --frozen test)
  elif [[ -x "$HOME/.blood/bin/blood" ]]; then
    (cd infusdk/blood && "$HOME/.blood/bin/blood" --frozen test)
  else
    echo "Skipping InfuSDK Blood tests because Blood is unavailable." >&2
  fi
fi

# The server embeds the generated routes and assets even in a test build.
if [[ ! -f infumap/src/web/dist_handlers.rs || ! -f infumap/dist/index.html ]]; then
  ./web/build.sh --dev
fi

cargo test --locked --manifest-path infumap/Cargo.toml "$@"

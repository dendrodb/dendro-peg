#!/usr/bin/env bash
# Regenerate the C++ parser from the vendored DuckDB v2.0.1 grammar plus the
# CLI shell extension overlay.  Overlays are applied as explicit grammar patches;
# the pristine vendor tree is never modified.
set -euo pipefail
cd "$(dirname "$0")/.."
ulimit -v 8388608 2>/dev/null || true
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
cargo build --offline --release -p dendro-peg-codegen >/dev/null

ARGS=(
  --grammar grammar/duckdb-v2.0.1
  --overlay grammar/cli-shell
  --overlay grammar/overlays
  --out generated/duckdb-v2.0.1
)

if [[ "${1:-}" == "--check" ]]; then
  exec ./target/release/dendro-peg-codegen "${ARGS[@]}" --check
fi
exec ./target/release/dendro-peg-codegen "${ARGS[@]}" "$@"

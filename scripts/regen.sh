#!/usr/bin/env bash
# Regenerate the generated parsers from the vendored DuckDB v2.0.1 grammar plus
# the CLI shell extension overlay.  Overlays are applied as explicit grammar
# patches; the pristine vendor tree is never modified.
#
# Generates both backends deterministically:
#   generated/duckdb-v2.0.1/       C++17 parser (shared C++ runtime in runtime/)
#   generated-rust/duckdb-v2.0.1/  Rust parser (crates/runtime + crates/parser)
#
# `--check` verifies both generated trees byte-for-byte.
set -euo pipefail
cd "$(dirname "$0")/.."
ulimit -v 8388608 2>/dev/null || true
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
cargo build --offline --release -p dendro-peg-codegen >/dev/null

COMMON=(
  --grammar grammar/duckdb-v2.0.1
  --overlay grammar/cli-shell
  --overlay grammar/overlays
)
CPP_ARGS=("${COMMON[@]}" --backend cpp --out generated/duckdb-v2.0.1)
RUST_ARGS=("${COMMON[@]}" --backend rust --out generated-rust/duckdb-v2.0.1)

if [[ "${1:-}" == "--check" ]]; then
  ./target/release/dendro-peg-codegen "${CPP_ARGS[@]}" --check
  ./target/release/dendro-peg-codegen "${RUST_ARGS[@]}" --check
  exit 0
fi
./target/release/dendro-peg-codegen "${CPP_ARGS[@]}" "$@"
./target/release/dendro-peg-codegen "${RUST_ARGS[@]}" "$@"

#!/usr/bin/env bash
# Regenerate the generated parsers from the vendored DuckDB v2.0.1 grammar.
#
# Two compile-time profiles are generated deterministically for both backends:
#   duckdb (CLI parity):
#     vendor grammar + grammar/cli-shell overlay
#     generated/duckdb-v2.0.1/       C++17 parser
#     generated-rust/duckdb-v2.0.1/  Rust parser
#   sqlite (superset):
#     vendor grammar + grammar/cli-shell + grammar/overlays/sqlite-*.overlay
#     generated/duckdb-v2.0.1-sqlite/       C++17 parser
#     generated-rust/duckdb-v2.0.1-sqlite/  Rust parser
#
# The pristine vendor tree is never modified; SQLite overlays are never loaded
# for the duckdb profile.  `--check` verifies all four generated trees
# byte-for-byte.
set -euo pipefail
cd "$(dirname "$0")/.."
ulimit -v 8388608 2>/dev/null || true
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
cargo build --offline --release -p dendro-peg-codegen >/dev/null

DUCKDB_COMMON=(
  --grammar grammar/duckdb-v2.0.1
  --overlay grammar/cli-shell
  --profile duckdb
)
SQLITE_COMMON=(
  --grammar grammar/duckdb-v2.0.1
  --overlay grammar/cli-shell
  --overlay grammar/overlays
  --profile sqlite
)
CPP_ARGS=("${DUCKDB_COMMON[@]}" --backend cpp --out generated/duckdb-v2.0.1)
RUST_ARGS=("${DUCKDB_COMMON[@]}" --backend rust --out generated-rust/duckdb-v2.0.1)
SQLITE_CPP_ARGS=("${SQLITE_COMMON[@]}" --backend cpp --out generated/duckdb-v2.0.1-sqlite)
SQLITE_RUST_ARGS=("${SQLITE_COMMON[@]}" --backend rust --out generated-rust/duckdb-v2.0.1-sqlite)

if [[ "${1:-}" == "--check" ]]; then
  ./target/release/dendro-peg-codegen "${CPP_ARGS[@]}" --check
  ./target/release/dendro-peg-codegen "${RUST_ARGS[@]}" --check
  ./target/release/dendro-peg-codegen "${SQLITE_CPP_ARGS[@]}" --check
  ./target/release/dendro-peg-codegen "${SQLITE_RUST_ARGS[@]}" --check
  exit 0
fi
./target/release/dendro-peg-codegen "${CPP_ARGS[@]}" "$@"
./target/release/dendro-peg-codegen "${RUST_ARGS[@]}" "$@"
./target/release/dendro-peg-codegen "${SQLITE_CPP_ARGS[@]}" "$@"
./target/release/dendro-peg-codegen "${SQLITE_RUST_ARGS[@]}" "$@"

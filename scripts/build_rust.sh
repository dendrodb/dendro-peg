#!/usr/bin/env bash
# Build the standalone Rust parser driver (`build/peg-cli-rust`) from the
# runtime crate, parser crate and committed generated Rust parser.
set -euo pipefail
cd "$(dirname "$0")/.."
ulimit -v 8388608 2>/dev/null || true
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
cargo build --offline --release -p dendro-peg-rust-parser --bin peg-cli-rust
mkdir -p build
cp target/release/peg-cli-rust build/peg-cli-rust

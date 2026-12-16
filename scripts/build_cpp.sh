#!/usr/bin/env bash
# Build the standalone C++ parser driver (`build/peg-cli`) from runtime sources
# and both committed generated parsers (duckdb default + sqlite via --profile).
# Requires g++ (C++17).
set -euo pipefail
cd "$(dirname "$0")/.."
ulimit -v 8388608 2>/dev/null || true
CXX="${CXX:-g++}"
OPT="${OPT:--O2}"
mkdir -p build
"$CXX" -std=c++17 ${OPT} -g0 \
  -I runtime/include -I generated/duckdb-v2.0.1 \
  runtime/src/tokenizer.cpp \
  runtime/src/normalize.cpp \
  runtime/src/matchers.cpp \
  runtime/src/engine.cpp \
  runtime/src/checks.cpp \
  generated/duckdb-v2.0.1/duckdb_peg_parser.cpp \
  generated/duckdb-v2.0.1-sqlite/duckdb_peg_parser.cpp \
  cpp/peg_cli.cpp \
  -o build/peg-cli

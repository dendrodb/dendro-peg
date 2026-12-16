# Provenance: DuckDB v2.0.1 PEG grammar

- Upstream repository: https://github.com/duckdb/duckdb
- Tag: `v2.0.1`
- Commit: `8d78114e90a53823803660bf821f6073ac87da8c`
- License: MIT (see `LICENSE-DUCKDB`)
- Retrieved from local sparse checkout of upstream v2.0.1 (`~/.cache/duckdb-src/repo`).

## Vendored files

- `statements/*.gram` — from `src/parser/peg/grammar/statements/` (41 files, unmodified).
- `keywords/*.list` — from `src/parser/peg/grammar/keywords/` (6 files, unmodified).

These files are the **pristine upstream baseline**.  Local SQLite compatibility
modifications are not applied in place; they will live in `grammar/overlays/`
as explicit, reviewable patches (see `docs/ADR-grammar-rule-compat.md`).

The grammar compiler in `crates/grammar` combines these files in the same order
and format as DuckDB's `scripts/parser/inline_grammar.py`, and its parser ports
DuckDB's `src/parser/peg/peg_parser.cpp` state machine.

## Checksums

`MANIFEST.sha256` records SHA-256 hashes of every vendored file.

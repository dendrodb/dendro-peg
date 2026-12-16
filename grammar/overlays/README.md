# SQLite compatibility overlays (reserved)

This directory is reserved for explicit PEG grammar overlays implementing
SQLite compatibility on top of the pristine DuckDB v2.0.1 grammar (plus the
CLI shell extension overlay in `grammar/cli-shell/`).

Phase 1 ships no overlays here.  The loader accepts `.overlay` files in this
directory, applies them in filename order after `grammar/cli-shell`, runs the
same validation/keyword/literal-table pipeline, and codegen produces the same
targets (no runtime `.gram` reading).

Overlay format and the compatibility invariants/upgrade process are defined in
`docs/ADR-grammar-rule-compat.md`.  The baseline DuckDB CLI gap report is
`docs/DUCKDB-SQLITE-DIFF.md` / `reports/duckdb_sqlite_diff.json`.

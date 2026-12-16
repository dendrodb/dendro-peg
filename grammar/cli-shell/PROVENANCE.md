# Vine: DuckDB CLI shell grammar extension

This directory contains an explicit dendro-peg overlay reproducing the grammar
changes installed by DuckDB v2.0.1's CLI shell (`ShellGrammarExtension` in
`tools/shell/shell_grammar_extension.cpp`, commit
`8d78114e90a53823803660bf821f6073ac87da8c`, MIT licensed; see
`grammar/duckdb-v2.0.1/LICENSE-DUCKDB`).

The unmodified DuckDB CLI always executes `CALL add_grammar_extension('shell')`
when it opens a database (see `tools/shell/shell_extension.cpp`), so the CLI
accepts a bare expression list or table name as a statement (e.g. `1 + 1`,
`tbl`).  The pristine PEG grammar in `grammar/duckdb-v2.0.1/` alone does not.
The default generation used for CLI-parity validation applies this overlay
together with the empty SQLite-compatibility overlay directory
`grammar/overlays/`.

The two parser-stage semantic checks performed by the extension's transformer
(`Mix of table names and expressions is not supported...` and
`Too many qualifiers encountered...`) are reproduced in
`runtime/src/checks.cpp`.

# Phase 2 deviations and implementation notes

Phase 2 adds the Rust codegen backend, safe Rust runtime (`crates/runtime`),
and compiled generated parser crate (`crates/parser`).  Acceptance behavior is
verified 1:1 against the unmodified DuckDB v2.0.1 CLI and against the existing
C++ generated parser/runtime.

## Fidelity result

- `reports/fidelity_4628_rust.json`: **0 mismatches** on the 4628-statement
  SQLite corpus (789 DuckDB parser rejections, 789 Rust parser rejections;
  382/407 by source) and **0 mismatches** on the 156-query DuckDB feature smoke
  corpus.
- Differential check Rust vs C++ runtimes on the same 4784 queries also gives
  0 accept/reject differences and 0 differences in verbose `PARSE_ERROR`
  messages (including parser-stage semantic check messages).
- C++ `reports/fidelity_4628.json` remains reproducible with
  `scripts/verify_fidelity.py --backend cpp`: same counts and 0 mismatches
  (only the checkout-dependent CLI path differs when run from a worktree).

## Known deviations / Rust-only additions

No known differences in generated grammar acceptance, rejection, error
classification, or error message text were found.  The following are
implementation/API notes rather than parser deviations:

1. **Rust `ParseOutcome.offset` diagnostic field**: C++ `ParseOutcome` exposes
   only `{accepted, syntax_error, message}`; the Rust outcome adds
   `offset: Option<usize>`.  It is the byte offset from normalize/tokenizer/
   matcher `ParseError`s, the byte offset of the furthest token reached for a
   generic `"syntax error"`, and `None` for parser-stage semantic rejections.
   It does not affect acceptance or messages.  The C++ runtime/API is unchanged.
2. **Byte-oriented Rust entry points**: `normalize_sql_bytes`,
   `parse_bytes`, `parse_sql_bytes`, and raw-byte stdin line reading in
   `peg-cli-rust` exist so invalid UTF-8 input produces the same
   `Invalid UTF-8 in query (...)` rejection and offset as the C++ runtime.
   `parse_sql(&str)` uses the same path.
3. **Rust `ParseError.syntax_error` flag**: all ParseErrors produced by
   normalize/tokenizer/atomic matchers set `syntax_error = true`, matching the
   C++ `ParseError` constructor default; semantic check rejections also report
   `syntax_error = true` with no message offset, matching `engine.cpp`.
4. **Generated Rust layout**: one `duckdb_peg_parser.rs` module compiled via
   `include!` into `crates/parser`, rather than `.hpp` + `.cpp`; it contains the
   same compiled rule functions, sorted literal-id sets, static literal/rule
   tables, packrat memo wrappers and terminal-override calls generated from the
   same IR/overlay pipeline.  `generated-rust/duckdb-v2.0.1/inlined_grammar.gram`
   is emitted alongside for auditability, matching the C++ tree.
5. **Rust CLI strings**: `peg-cli-rust --version` identifies the Rust parser;
   `--query`/`--stdin`/`--stdin-verbose` outputs (`ACCEPT`, `PARSE_ERROR`,
   `PARSE_ERROR<TAB>message`), mode semantics, and exit codes mirror
   `cpp/peg_cli.cpp`.
6. **Preserved upstream quirks**: ports intentionally preserve DuckDB v2.0.1
   behavior including ignored `!` lookahead in the grammar parser,
   `StripUnicodeSpaces` skipping quoted strings and `--` comments but not block
   comments (and replacing unicode spaces with a number of spaces matching the
   original byte length), the state-machine position behavior around dollar
   quotes, tokenizer final-token direct push flags, reserved-identifier keyword
   mask bypass, and duplicate scientific-notation rejection.  Runtime unit
   tests document these.

## Still unimplemented (unchanged scope)

- DuckDB AST / SQLStatement transformer output and AST golden oracle.
- Actual SQLite dialect overlay implementation / runtime dialect profile
  selection (typeless columns, STRICT/AUTOINCREMENT, triggers, pragma, bracket
  identifier lexer profile, etc. remain Phase 2/3 work from the ADR).
- SQL execution / binding.

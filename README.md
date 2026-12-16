# dendro-peg

Faithful reimplementation of DuckDB v2.0.1's PEG parser mechanism in Rust
(grammar compiler / codegen) with generated C++17 and Rust parser backends and
matching runtimes, built to validate 1:1 parser behavior against unmodified
DuckDB v2.0.1 while leaving a clean path to a SQLite-compatible dialect.

- Upstream grammar: DuckDB v2.0.1 (`8d78114e90a53823803660bf821f6073ac87da8c`),
  vendored pristine under `grammar/duckdb-v2.0.1/` with MIT license/provenance.
- Generated parsers (same grammar IR + overlay pipeline, two backends):
  - C++17: `generated/duckdb-v2.0.1/` + shared runtime `runtime/`.
  - Rust: `generated-rust/duckdb-v2.0.1/` + safe Rust runtime `crates/runtime`
    and compiled parser crate `crates/parser` (`include!` of the generated file).
- No runtime `.gram` reading, no hand-written SQL recognition subset.
- Rust workspace: `crates/grammar` (DuckDB PEGParser port, validations, keyword
  maps/literal table, overlays, macro expansion), `crates/codegen` (`Backend`
  trait; C++ and Rust backends), `crates/runtime` (pure-std Rust runtime port),
  `crates/parser` (generated Rust parser + `peg-cli-rust`).

## Status (Phase 1 + Phase 2)

| Item | Result |
|---|---|
| Pristine combined grammar | Byte-identical to DuckDB v2.0.1 `inlined_grammar.gram` (78849 bytes / 2461 lines) |
| SQLite corpus fidelity (4628 statements: 2234 compat + 2394 SQLite-legal regress), **C++ backend** | **0 differences** vs unmodified DuckDB v2.0.1 CLI accept / `Parser Error:` classification (789 rejects each: 382 compat + 407 regress) |
| SQLite corpus fidelity (4628 statements), **Rust backend** | **0 differences** vs unmodified DuckDB v2.0.1 CLI accept / `Parser Error:` classification (789 rejects each: 382 compat + 407 regress) |
| DuckDB feature smoke (`tests/duckdb_feature_smoke.txt`, 156 statements incl. PIVOT, QUALIFY, FROM-first, star modifiers, lambdas/named args, COPY/EXPORT, windows, etc.) | **0 differences** for both C++ and Rust backends (all 156 accepted by both and by DuckDB) |
| Parser error split on SQLite corpus | 286 PEG syntax errors + 503 parser-stage semantic `ParserException`s; 3839 parser-accepted (3094 later Catalog/Binder/etc. errors, 745 no error) |
| C++ generation/build tests | `cargo test` compiles generated C++ with g++, runs edge cases; `scripts/regen.sh --check` reproduces committed artifacts |
| Rust backend/runtime | Generates Rust rule functions/tables from the same IR/overrides; safe Rust runtime ports normalize/tokenizer/matchers/engine/checks; `cargo test --offline` compiles and executes generated Rust parser; 0 accept/reject and verbose-message differences vs the C++ runtime on the full corpus + smoke |
| SQLite overlay / AST transformer | Not implemented yet (designed in ADR/architecture) |

Reports:
- `reports/fidelity_4628.json` — generated C++ parser vs DuckDB CLI on 4628 corpus + 156 smoke.
- `reports/fidelity_4628_rust.json` — generated Rust parser vs DuckDB CLI on 4628 corpus + 156 smoke (0 mismatches).
- `reports/duckdb_sqlite_diff.json` + `docs/DUCKDB-SQLITE-DIFF.md` — DuckDB vs SQLite legal SQL gap classification and priorities.
- `docs/ADR-grammar-rule-compat.md` — pristine vendor / overlay / dialect / dual-oracle compatibility design.
- `docs/ARCHITECTURE.md` — pipeline, runtimes, codegen backend abstraction, Rust backend/runtime, roadmap.
- `docs/DEVIATIONS.md` — Phase 2 implementation notes and any known deviations/non-deviations.

### CLI shell extension note

The unmodified DuckDB v2.0.1 CLI always runs `CALL add_grammar_extension('shell')`
(`tools/shell/shell_grammar_extension.cpp`), which appends
`ExpressionStatement <- List(ExpressionAlias)` to `Statement`. To align with the
untouched CLI oracle, the default `scripts/regen.sh` applies that grammar
extension as an explicit, separate overlay from `grammar/cli-shell/` (rules are
still compiled by the same grammar compiler/codegen) and reproduces its two
parser-stage checks. Omitting `--overlay grammar/cli-shell` generates the
pristine DuckDB library PEG grammar; the pristine build also has **0 differences**
on the 4628 corpus (bare expression statements simply are not part of that
language).

## Quick start

Requirements: Rust (edition 2021, std only, `--offline` build works), g++ (C++17),
Python 3 (scripts only). DuckDB CLI is needed only as the verification oracle
(scripts accept `--duckdb-bin`; the SQLite corpus defaults to the sibling
`dendro-parse/tests/corpus`, including `../dendro-db/dendro-parse` when this repo
is checked out as a worktree).

```bash
# Regenerate committed C++ and Rust parsers from vendor + cli-shell overlay
# (--check verifies both generated/ and generated-rust/ byte-for-byte, offline)
./scripts/regen.sh --check

# Build standalone parser drivers (build/peg-cli and build/peg-cli-rust)
./scripts/build_cpp.sh
./scripts/build_rust.sh

# Parse a query or a batch (one query per line -> ACCEPT / PARSE_ERROR)
./build/peg-cli --query "SELECT * FROM t PIVOT (sum(x) FOR x IN ('a','b'))"
./build/peg-cli-rust --query "SELECT * FROM t PIVOT (sum(x) FOR x IN ('a','b'))"
printf "SELECT 1\nSELEC 1\n" | ./build/peg-cli --stdin
printf "SELECT 1\nSELEC 1\n" | ./build/peg-cli-rust --stdin
./build/peg-cli-rust --stdin-verbose

# Tests: grammar/codegen/runtime/parser unit + integration, compiles generated
# C++ with g++ and compiled generated Rust via crates/parser
bash -c 'ulimit -v 8388608; CARGO_BUILD_JOBS=1 cargo test --offline'

# Full fidelity check vs DuckDB CLI (4628 corpus + 156 smoke; ~35-50s with --jobs 12)
python3 -I scripts/verify_fidelity.py --backend cpp --jobs 12   # reports/fidelity_4628.json
python3 -I scripts/verify_fidelity.py --backend rust --jobs 12  # reports/fidelity_4628_rust.json
python3 -I scripts/verify_fidelity.py --backend both --jobs 12  # both, one oracle pass

# Reproduce DuckDB vs SQLite gap report (calls DuckDB CLI; ~35s with --jobs 12)
python3 -I scripts/duckdb_sqlite_diff.py --jobs 12
```

Memory discipline: when running Cargo/large compiles use
`bash -c 'ulimit -v 8388608; CARGO_BUILD_JOBS=1 cargo ...'`; scripts use the
cached CLI/corpus paths by default and accept explicit `--corpus-dir` /
`--duckdb-bin`.

## Repository layout

```
Cargo.toml, Cargo.lock
crates/grammar/                 Rust grammar loader/parser/validator/keyword/literal/overlay/IR
crates/codegen/                 Backend trait, C++ backend (cpp.rs), Rust backend (rust.rs), CLI, tests
crates/runtime/                 Safe Rust runtime: types, normalize, tokenizer, matchers, engine, checks
crates/parser/                  Compiled generated Rust parser (`include!`) + peg-cli-rust binary + tests
runtime/include/dendro_peg/     C++ runtime header (tokenizer, matcher/engine API, parse tree)
runtime/src/                    C++ tokenizer, normalize, matchers, engine, parser-stage checks
cpp/peg_cli.cpp                 minimal C++ parser CLI (--query/--stdin/--stdin-verbose)
grammar/duckdb-v2.0.1/          Pristine vendored .gram/.list + LICENSE-DUCKDB + PROVENANCE/MANIFEST
grammar/cli-shell/              explicit overlay reproducing DuckDB CLI ShellGrammarExtension
grammar/overlays/               reserved for future SQLite compatibility overlays
generated/duckdb-v2.0.1/        committed generated C++ parser + inlined_grammar.gram (auditable)
generated-rust/duckdb-v2.0.1/   committed generated Rust parser module + inlined_grammar.gram (auditable)
scripts/regen.sh                deterministic C++ + Rust codegen; --check verifies both generated trees
scripts/build_cpp.sh            g++ build of build/peg-cli
scripts/build_rust.sh           cargo release build of build/peg-cli-rust
scripts/verify_fidelity.py      generated C++/Rust parser vs DuckDB CLI on 4628 corpus + feature smoke
scripts/duckdb_sqlite_diff.py   DuckDB CLI gap classification vs SQLite legal corpus -> JSON + docs
tests/duckdb_feature_smoke.txt  156 DuckDB-enhanced SQL syntax smoke statements
docs/, reports/                 ADR, architecture, deviations, generated reports
```

## Scope and non-goals

In scope (Phase 1 + Phase 2): PEG grammar parsing/validation/IR, C++ and Rust
codegen backends sharing the same IR/tables, compiling runtimes with
DuckDB v2.0.1 CLI-parity tokenizer/matcher/parser-stage checks, full corpus and
feature smoke 1:1 verification for both backends, SQLite gap report,
compatibility ADR, overlay mechanism (with CLI shell extension applied).

Out of scope so far: DuckDB AST/SQLStatement transformer output (only
recognition + parser-stage validation), SQL execution/binding, actual SQLite
overlay implementation or runtime dialect selection, full DuckDB repository
vendoring.

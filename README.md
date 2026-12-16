# dendro-peg

Faithful reimplementation of DuckDB v2.0.1's PEG parser mechanism in Rust
(grammar compiler / codegen) with a C++17 generated parser runtime, built to
validate 1:1 parser behavior against unmodified DuckDB v2.0.1 while leaving a
clean path to a SQLite-compatible dialect and a future Rust codegen backend.

- Upstream grammar: DuckDB v2.0.1 (`8d78114e90a53823803660bf821f6073ac87da8c`),
  vendored pristine under `grammar/duckdb-v2.0.1/` with MIT license/provenance.
- Generated parser: C++17 standalone files under `generated/duckdb-v2.0.1/`
  plus runtime under `runtime/`; no runtime `.gram` reading, no hand-written SQL
  recognition subset.
- Rust workspace: `crates/grammar` (DuckDB PEGParser port, validations, keyword
  maps/literal table, overlays, macro expansion) and `crates/codegen`
  (backend abstraction; C++ backend implemented; Rust backend reserved/designed).

## Status (Phase 1)

| Item | Result |
|---|---|
| Pristine combined grammar | Byte-identical to DuckDB v2.0.1 `inlined_grammar.gram` (78849 bytes / 2461 lines) |
| SQLite corpus fidelity (4628 statements: 2234 compat + 2394 SQLite-legal regress) | **0 differences** vs unmodified DuckDB v2.0.1 CLI accept / `Parser Error:` classification (789 rejects each: 382 compat + 407 regress) |
| DuckDB feature smoke (`tests/duckdb_feature_smoke.txt`, 156 statements incl. PIVOT, QUALIFY, FROM-first, star modifiers, lambdas/named args, COPY/EXPORT, windows, etc.) | **0 differences** (all 156 accepted by both) |
| Parser error split on SQLite corpus | 286 PEG syntax errors + 503 parser-stage semantic `ParserException`s; 3839 parser-accepted (3094 later Catalog/Binder/etc. errors, 745 no error) |
| C++ generation/build tests | `cargo test` compiles generated C++ with g++, runs edge cases; `scripts/regen.sh --check` reproduces committed artifacts |
| SQLite overlay / Rust codegen backend / AST transformer | Not implemented in Phase 1 (designed in ADR/architecture) |

Reports:
- `reports/fidelity_4628.json` — generated C++ parser vs DuckDB CLI on 4628 corpus + 156 smoke.
- `reports/duckdb_sqlite_diff.json` + `docs/DUCKDB-SQLITE-DIFF.md` — DuckDB vs SQLite legal SQL gap classification and priorities.
- `docs/ADR-grammar-rule-compat.md` — pristine vendor / overlay / dialect / dual-oracle compatibility design.
- `docs/ARCHITECTURE.md` — pipeline, runtime, codegen backend abstraction, Rust backend plan, roadmap.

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
(scripts accept `--duckdb-bin`).

```bash
# Regenerate committed C++ parser from vendor + cli-shell overlay (deterministic check)
./scripts/regen.sh --check

# Build standalone C++ parser driver (build/peg-cli)
./scripts/build_cpp.sh

# Parse a query or a batch (one query per line -> ACCEPT / PARSE_ERROR)
./build/peg-cli --query "SELECT * FROM t PIVOT (sum(x) FOR y IN ('a','b'))"
printf "SELECT 1\nSELEC 1\n" | ./build/peg-cli --stdin
./build/peg-cli --stdin-verbose

# Tests: grammar/codegen unit + integration, compiles generated C++ with g++
bash -c 'ulimit -v 8388608; CARGO_BUILD_JOBS=1 cargo test --offline'

# Full fidelity check vs DuckDB CLI (4628 corpus + 156 smoke; ~45s with --jobs 12)
python3 -I scripts/verify_fidelity.py --jobs 12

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
crates/codegen/                 Backend trait, C++ backend, codegen CLI, tests
runtime/include/dendro_peg/     C++ runtime header (tokenizer, matcher/engine API, parse tree)
runtime/src/                    tokenizer, normalize, matchers, engine, parser-stage checks
cpp/peg_cli.cpp                 minimal C++ parser CLI (--query/--stdin/--stdin-verbose)
grammar/duckdb-v2.0.1/          PRistine vendored .gram/.list + LICENSE-DUCKDB + PROVENANCE/MANIFEST
grammar/cli-shell/              explicit overlay reproducing DuckDB CLI ShellGrammarExtension
grammar/overlays/               reserved for future SQLite compatibility overlays
generated/duckdb-v2.0.1/        committed generated C++ parser + inlined_grammar.gram (auditable)
scripts/regen.sh                deterministic codegen; --check verifies generated files
scripts/build_cpp.sh            g++ build of build/peg-cli
scripts/verify_fidelity.py      generated C++ vs DuckDB CLI on 4628 corpus + feature smoke
scripts/duckdb_sqlite_diff.py   DuckDB CLI gap classification vs SQLite legal corpus -> JSON + docs
tests/duckdb_feature_smoke.txt  156 DuckDB-enhanced SQL syntax smoke statements
docs/, reports/                 ADR, architecture, generated reports
```

## Scope and non-goals (Phase 1)

In scope: PEG grammar parsing/validation/IR, C++ codegen + compiling runtime,
DuckDB v2.0.1 CLI-parity tokenizer/matcher/parser-stage checks, full corpus and
feature smoke 1:1 verification, SQLite gap report, compatibility ADR, overlay
mechanism (with CLI shell extension applied).

Out of scope in Phase 1: DuckDB AST/SQLStatement transformer output (only
recognition + parser-stage validation), SQL execution/binding, actual SQLite
overlay implementation or runtime dialect selection, Rust codegen backend
(shared IR/backend trait/plan documented), full DuckDB repository vendoring.

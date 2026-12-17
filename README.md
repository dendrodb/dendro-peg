# dendro-peg

Faithful reimplementation of DuckDB v2.0.1's PEG parser mechanism in Rust
(grammar compiler / codegen) with generated C++17 and Rust parser backends and
matching runtimes.  The repository provides two compile-time profiles built
from the same pristine upstream grammar and shared IR/codegen pipeline:

- **duckdb** (CLI parity): pristine DuckDB v2.0.1 grammar + the CLI shell
  grammar extension; 0 differences against the unmodified DuckDB v2.0.1 CLI.
- **sqlite** (superset): duckdb profile + explicit SQLite grammar overlays
  (`grammar/overlays/sqlite-*.overlay`), a profile-gated lexer extension
  (bracket-quoted identifiers), and profile-gated parser-stage semantic
  policies.  Accepts both DuckDB SQL and all SQLite 3.50.4 legal SQL in the
  verification corpus.

Upstream grammar: DuckDB v2.0.1 (`8d78114e90a53823803660bf821f6073ac87da8c`),
vendored pristine under `grammar/duckdb-v2.0.1/` with MIT license/provenance.
No runtime `.gram` reading and no hand-written SQL recognition subset exist in
either runtime.

## Generated parsers and profiles

| Profile | Grammar inputs | C++17 artifact (shared `runtime/`) | Rust artifact (`crates/runtime` + `crates/parser`) |
|---|---|---|---|
| `duckdb` (default) | vendor + `grammar/cli-shell` | `generated/duckdb-v2.0.1/` | `generated-rust/duckdb-v2.0.1/` |
| `sqlite` | vendor + `grammar/cli-shell` + `grammar/overlays/sqlite-*.overlay` | `generated/duckdb-v2.0.1-sqlite/` | `generated-rust/duckdb-v2.0.1-sqlite/` |

The generated parsers embed all compiled rules/literal tables.  Profiles are
selected at compile time by `dendro-peg-codegen --profile duckdb|sqlite`; the
profile hook in the generated wrapper only selects the profile-gated lexer /
parser-stage runtime configuration (`PROFILE_CONFIGS` in `crates/runtime` and
`ProfileConfig` in `runtime/include/dendro_peg/runtime.hpp`).  SQLite overlays
are never loaded by the duckdb profile.

`build/peg-cli` and `build/peg-cli-rust` link both profiles and accept
`--profile duckdb|sqlite` (default `duckdb`), e.g.:

```bash
./build/peg-cli --profile sqlite --query "CREATE TABLE t (a INTEGER) STRICT"
./build/peg-cli-rust --profile sqlite --stdin < /path/to/sqlite.sql
```

## Status (Phase 1 + Phase 2 + SQLite superset profile)

| Item | Result |
|---|---|
| Pristine combined grammar | Byte-identical to DuckDB v2.0.1 `inlined_grammar.gram` (78849 bytes / 2461 lines) |
| DuckDB baseline fidelity (4628 corpus: compat 2234 + regress legal 2394), C++ & Rust | **0 mismatches** vs unmodified DuckDB v2.0.1 CLI (`reports/fidelity_4628.json`, `reports/fidelity_4628_rust.json`); 789 rejects each |
| DuckDB feature smoke (156 statements) | **0 mismatches** for both backends (all 156 accepted) |
| SQLite superset profile, C++ & Rust (`sqlite` profile) | SQLite legal **4624/4624 accepted** (legal gap **0**); SQLite syntax-error **7/7 rejected**; DuckDB smoke **156/156 accepted**; DuckDB baseline **0 mismatches** |
| Baseline gap resolution (789 DuckDB parser rejects on 4628) | All 785 SQLite-legal rows accepted; the 4 SQLite syntax-error rows remain rejected; residual SQLite-legal gap **0** |
| SQLite profile parity | C++ vs Rust verbose output identical on all 4631 corpus + 156 smoke rows (0 mismatches) |
| Generated artifacts / determinism | `scripts/regen.sh --check` verifies all four generated trees byte-for-byte (duckdb/sqlite × C++/Rust) |
| Tests | `cargo test --offline` covers grammar, overlays/profile isolation, runtime tokenizer/matchers/checks, generated Rust parser, compiled C++ parser (g++), grammar acceptance families, 7 SQLite syntax-error negatives and corpus/smoke gates |

Reports:
- `reports/fidelity_4628.json` — generated C++ duckdb parser vs DuckDB CLI on 4628 corpus + 156 smoke (0 mismatches).
- `reports/fidelity_4628_rust.json` — generated Rust duckdb parser vs DuckDB CLI on 4628 corpus + 156 smoke (0 mismatches).
- `reports/sqlite_superset_4628.json` — combined SQLite superset report (both backends, SQLite corpus/oracle, smoke, DuckDB baseline + gap resolution, cross-backend parity).
- `reports/sqlite_superset_cpp.json`, `reports/sqlite_superset_rust.json` — per-backend SQLite superset reports.
- `reports/duckdb_sqlite_diff.json` + `docs/DUCKDB-SQLITE-DIFF.md` — baseline DuckDB vs SQLite legal SQL gap classification/priorities (before overlays).
- `docs/SQLITE-SUPERSET.md` — SQLite profile scope, overlay/lexer/checks inventory, ambiguity/deviations and reproduction.
- `docs/ADR-grammar-rule-compat.md` — pristine vendor / overlay / dialect / dual-oracle compatibility design.
- `docs/ARCHITECTURE.md` — pipeline, runtimes, codegen backend abstraction, profiles, roadmap.
- `docs/DEVIATIONS.md` — implementation notes and known deviations.

### CLI shell extension note

The unmodified DuckDB v2.0.1 CLI always runs `CALL add_grammar_extension('shell')`
(`tools/shell/shell_grammar_extension.cpp`), which appends
`ExpressionStatement <- List(ExpressionAlias)` to `Statement`. To align with the
untouched CLI oracle, the `duckdb` profile applies that grammar extension as an
explicit, separate overlay from `grammar/cli-shell/` (rules are still compiled
by the same grammar compiler/codegen) and reproduces its two parser-stage
checks. Omitting `--overlay grammar/cli-shell` generates the pristine DuckDB
library PEG grammar.

## Quick start

Requirements: Rust (edition 2021, std only, `--offline` build works), g++ (C++17),
Python 3 (scripts only). DuckDB CLI is needed only as the verification oracle
(scripts accept `--duckdb-bin`; the SQLite corpus defaults to the sibling
`dendro-parse/tests/corpus`, including `../dendro-db/dendro-parse` when this repo
is checked out as a worktree).

```bash
# Regenerate committed C++ and Rust parsers for both profiles
# (--check verifies generated/, generated-rust/ for duckdb and sqlite byte-for-byte)
./scripts/regen.sh --check

# Build standalone parser drivers (build/peg-cli and build/peg-cli-rust;
# both support --profile duckdb|sqlite)
./scripts/build_cpp.sh
./scripts/build_rust.sh

# Parse with the default duckdb profile or the sqlite superset profile
./build/peg-cli --query "SELECT * FROM t PIVOT (sum(x) FOR x IN ('a','b'))"
./build/peg-cli --profile sqlite --query "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT) STRICT"
./build/peg-cli-rust --profile sqlite --query "PRAGMA foreign_keys = ON"
printf "SELECT 1\nSELEC 1\n" | ./build/peg-cli --stdin
printf "SELECT 1\nSELEC 1\n" | ./build/peg-cli-rust --profile sqlite --stdin
./build/peg-cli-rust --stdin-verbose

# Cross-repo SLT(Duck) e2e boundary gate: verifies parser baselines stay
# zero-regression, SLT(Duck) e2e reports have silent_loss == 0, and target
# oracle semantic reports pass -> reports/e2e_slt_duck.json
python3 -I scripts/verify_e2e_slt_duck.py

# Tests: grammar/codegen/runtime/parser unit + integration, compiles generated
# C++ with g++ and compiled generated Rust via crates/parser
bash -c 'ulimit -v 8388608; CARGO_BUILD_JOBS=1 cargo test --offline'

# DuckDB baseline fidelity vs DuckDB CLI (4628 corpus + 156 smoke)
python3 -I scripts/verify_fidelity.py --backend both --jobs 12

# SQLite superset verification (SQLite corpus + smoke + DuckDB baseline,
# C++ and Rust, cross-backend parity) -> reports/sqlite_superset_*.json
python3 -I scripts/verify_sqlite_superset.py --jobs 12

# Reproduce the pre-overlay DuckDB vs SQLite gap report (calls DuckDB CLI)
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
crates/codegen/                 Backend trait, C++ backend (cpp.rs), Rust backend (rust.rs), profile API, CLI
crates/runtime/                 Safe Rust runtime: types/profile config, normalize, tokenizer, matchers, engine, checks
crates/parser/                  Compiled generated Rust parsers (duckdb + sqlite modules) + peg-cli-rust
runtime/include/dendro_peg/     C++ runtime header (profile config, tokenizer, matcher/engine API, parse tree)
runtime/src/                    C++ tokenizer, normalize, matchers, engine, parser-stage checks
cpp/peg_cli.cpp                 minimal dual-profile C++ parser CLI (--profile/--query/--stdin/--stdin-verbose)
grammar/duckdb-v2.0.1/          Pristine vendored .gram/.list + LICENSE-DUCKDB + PROVENANCE/MANIFEST
grammar/cli-shell/              explicit overlay reproducing DuckDB CLI ShellGrammarExtension
grammar/overlays/               SQLite superset overlays (sqlite-*.overlay, applied only to sqlite profile)
generated/duckdb-v2.0.1/        committed generated C++ duckdb parser + inlined_grammar.gram
generated/duckdb-v2.0.1-sqlite/ committed generated C++ sqlite parser + inlined_grammar.gram
generated-rust/duckdb-v2.0.1/   committed generated Rust duckdb parser + inlined_grammar.gram
generated-rust/duckdb-v2.0.1-sqlite/ committed generated Rust sqlite parser + inlined_grammar.gram
scripts/regen.sh                deterministic C++ + Rust codegen for both profiles; --check verifies all
scripts/build_cpp.sh            g++ build of build/peg-cli (dual-profile)
scripts/build_rust.sh           cargo release build of build/peg-cli-rust (dual-profile)
scripts/verify_fidelity.py      duckdb profile vs DuckDB CLI on 4628 corpus + feature smoke
scripts/verify_sqlite_superset.py sqlite profile + baseline verification -> sqlite_superset_* reports
scripts/duckdb_sqlite_diff.py   baseline DuckDB CLI gap classification vs SQLite legal corpus -> JSON + docs
tests/duckdb_feature_smoke.txt  156 DuckDB-enhanced SQL syntax smoke statements
tests/sqlite_superset_smoke.txt SQLite superset profile smoke (45 corpus-verified rows)
docs/, reports/                 ADR, architecture, SQLite superset notes, deviations, generated reports
```

## Parse-tree bridge API

The Rust parser exports `parse_sql_tree(sql, profile)` /
`parse_sql_tree_bytes(sql, profile)` taking a `DialectProfile` enum
(`DialectProfile::DuckDb` or `DialectProfile::Sqlite`) and returning
`ParseTree { normalized_sql, tokens, nodes, root }`.  `dendro-parse` consumes
this tree for the SLT(Duck) DuckDB->IR lowering (`duckdb.*` dialect nodes +
`std.encoding_style` byte2byte chunks); parsing/emit stay in `dendro-parse` and
`dendro-gate` handles only wire dialects.  The vendored grammar and
accept/reject classification are unchanged.  See docs/SLT-DUCK-E2E.md.

## Scope and non-goals

In scope: PEG grammar parsing/validation/IR, C++ and Rust codegen backends
sharing the same IR/tables, compiling runtimes with DuckDB v2.0.1 CLI-parity
semantics, DuckDB CLI-parity and SQLite superset profiles (overlays, lexer
profile, parser-stage policies), full corpus/smoke verification for both
backends, deterministic regeneration, and dual-oracle reports.

Out of scope so far: DuckDB AST/SQLStatement transformer output (only
recognition + parser-stage validation), SQL execution/binding, AST transform
for SQLite (parse-only superset; no SQLite AST/affinity mapping yet), full
DuckDB repository vendoring.

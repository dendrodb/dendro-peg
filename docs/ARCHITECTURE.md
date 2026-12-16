# Architecture and roadmap

## 1. Pipeline

```
grammar/duckdb-v2.0.1/{statements/*.gram,keywords/*.list}   (pristine vendor, MIT)
grammar/cli-shell/0001-shell-cli.overlay                    (CLI parity extension)
grammar/overlays/sqlite-*.overlay                           (sqlite profile only)
                  │
                  ▼  crates/grammar::loader
   build combined grammar text (byte-identical to DuckDB inline_grammar.py output
   for pristine; overlay comment blocks appended for profile builds)
                  │
                  ▼  crates/grammar::grammar  (port of DuckDB PEGParser::ParseRules)
   PEG AST: rules / ordered choice / sequence / ? * + / ! / macros / regex tokens
                  │
                  ▼  crates/grammar::keyword + loader validations
   duplicate/undefined/unused checks, keyword lists validation,
   keyword maps derived from keyword rules, case-insensitive literal table
                  │
                  ▼  crates/grammar::overlay
   explicit .overlay directives (add/replace rule or choice, prepend, remove,
   replace-choice) — applied in filename order for the selected profile
                  │
                  ▼  crates/grammar::expand
   expand List(D)/Parens(D), reachability from Program, terminal override split
                  │
                  ▼  crates/codegen (Backend trait, CodegenProfile::{DuckDb,Sqlite})
   ├─ C++ backend  → generated/<profile>/duckdb_peg_parser.{hpp,cpp} + runtime/ (C++17)
   └─ Rust backend → generated-rust/<profile>/duckdb_peg_parser.rs + crates/runtime + crates/parser
                  │
                  ▼  runtime (two faithful ports of the same DuckDB semantics)
   normalize/tokenizer(+profile config) → atomic special matchers
   → PEG engine (packrat + parse tree) → parser-stage semantic checks(+profile policy)
                  │
                  ▼
   cpp/peg_cli.cpp (build/peg-cli --profile duckdb|sqlite)
   crates/parser/src/bin/peg-cli-rust.rs (build/peg-cli-rust --profile duckdb|sqlite)
```

The generated parsers never read `.gram` files at runtime and contain no
hand-written SQL recognition branches; all syntax acceptance comes from the
compiled grammar IR.  Profiles are compile-time artifacts generated from the
same pipeline.  The profile only selects an explicit runtime configuration
(`ProfileConfig` / `PROFILE_CONFIGS`: lexer bracket-identifier extension and
SQLite parser-stage policy flags); the generated grammar tables themselves are
produced by the overlay pipeline.  The C++ runtime and generated parser remain
the bootstrap/oracle implementation; the Rust backend/runtime are verified
against the same DuckDB CLI and against the C++ runtime.

## 2. Rust crates

### `crates/grammar` (`dendro-peg-grammar`)

- `grammar.rs`: IR (`Expr`, `Rule`, `Grammar`) and a byte-faithful port of
  DuckDB v2.0.1 `PEGParser::ParseRules` + expression parser.  Notably `!X` is
  parsed and dropped exactly like upstream v2.0.1 (`!ReservedKeyword` behaves
  as `ReservedKeyword`), and rule termination requires a newline outside
  brackets without a trailing `/`.
- `loader.rs`: reproduces `inline_grammar.py` file ordering/format and
  validations (duplicate/undefined references, unused rule warnings, keyword
  reserved/unreserved conflict, bare-label subset rule).  `combined_contents`
  matches upstream `inlined_grammar.gram` byte-for-byte for pristine v2.0.1.
- `keyword.rs`: derives the six keyword categories from keyword grammar rules
  the same way `ParsedGrammarKeywordHelper` does; builds the case-insensitive
  literal table with category flags and the identifier masks ported from
  `DefaultKeywordMaps::GetIdentifierMask`.  Overlay keyword additions therefore
  flow through the same derivation (no second keyword table).
- `overlay.rs`: explicit `.overlay` directives mirroring DuckDB
  `GrammarChange` operations; see `docs/ADR-grammar-rule-compat.md`.  Applied
  only to the `sqlite` profile; the `duckdb` profile loads only
  `grammar/cli-shell`.
- `expand.rs`: expands parameterized rules (`List(D)`, `Parens(D)`) with
  DuckDB's caller-environment/count checks and computes reachability.

### `crates/codegen` (`dendro-peg-codegen`)

- `backend.rs`: `Backend` trait, `CodegenProfile::{DuckDb, Sqlite}`,
  `GeneratedFile`; `generate_with_profile` is used by the CLI and tests,
  while `generate` remains the duckdb-profile default API.
- `cpp.rs`: emits `duckdb_peg_parser.cpp/.hpp` and `inlined_grammar.gram`.
  Each non-override rule/expression node becomes a static C++ function; choice
  over literals is compressed into a sorted literal-id set; rules with the
  DuckDB packrat memoized names (`Expression`, `TableRef`, `ParensTableRef`,
  `Identifier`, `ColId`, `CatalogQualification`, `SchemaQualification`,
  `ReservedSchemaQualification`) get a memo wrapper; terminal overrides call
  runtime atomic matchers.  For `CodegenProfile::Sqlite` the generated
  namespace is `dendro_peg_generated_sqlite` and `parse_sql` calls
  `dendro_peg::parse_with_profile(..., DialectProfile::SQLITE)`; the duckdb
  profile output is byte-identical to the Phase 2 artifacts.
- `rust.rs`: emits `duckdb_peg_parser.rs` and `inlined_grammar.gram` using the
  same `collect_rules` reachability walk, `expand_rule`, `LiteralTable`,
  `KeywordMaps` and terminal overrides as the C++ backend.  Generated rule and
  expression functions return `Result<Option<NodeId>, ParseError>` (explicit
  error propagation replaces C++ `ParseError` exceptions), use
  `MatchState<'_>` (arena `NodeId` parse tree, packrat memo, token matcher
  state), the same sorted literal-id sets, the same memoized rule set and the
  same terminal-override calls.  Literal and rule-name tables are static arrays
  (`K_LITERALS`, `K_RULE_NAMES`, `K_GRAMMAR_SPEC`); `parse_sql(&str)` and
  `parse_sql_bytes(&[u8])` call the shared Rust engine.  For the sqlite profile
  the wrapper calls `parse_with_profile`/`parse_bytes_with_profile` with
  `DialectProfile::Sqlite`.
- `overrides.rs`: port of `ParsedGrammar::BuildTerminalRuleOverrides` and
  `MatcherFactory` suggestion states.
- `bin/dendro-peg-codegen.rs`: CLI with `--grammar`, repeated `--overlay`,
  `--out`, `--backend cpp|rust`, `--profile duckdb|sqlite`, `--check`
  (byte-for-byte reproduction check).

### `crates/runtime` (`dendro-peg-runtime`)

Pure-std, `#![forbid(unsafe_code)]` port of `runtime/src/*.cpp`; no runtime
file IO.  Modules mirror the C++ files:

- `types.rs`: `ParseError`/`ParseOutcome`, token/literal/grammar-spec types,
  `Node`/`NodeId` arena tree, keyword flags and `SuggestionState`,
  `DialectProfile`, `ProfileConfig` and the explicit `PROFILE_CONFIGS` table.
- `normalize.rs`: UTF-8 validator (same invalid-position / byte-mismatch
  classification as the C++/utf8proc port) and `StripUnicodeSpaces` with
  byte-length-preserving space replacement, ported control flow included.
- `tokenizer.rs`: byte-for-byte port of the DuckDB parser tokenizer states
  (keywords, quoted identifiers, strings/prefix/E-strings/dollar quotes,
  nested block comments, compound colon operators, operator trimming,
  `;` TERMINATOR, `END_OF_INPUT`, token flags, literal-table lookup).  The
  `sqlite` profile additionally enables SQLite bracket-quoted identifiers
  (`[name]`) via `PROFILE_CONFIGS.bracket_identifiers`; list/slice punctuation
  and empty `[]` array bounds retain DuckDB bracket tokenization (see
  `docs/SQLITE-SUPERSET.md`).
- `matchers.rs`: `MatchState` and all atomic matchers (Identifier /
  ReservedIdentifier suggestion-state masks, NumberLiteral incl. duplicate
  scientific error, StringLiteral prefixes/dollar/continuation, DottedName,
  Operator/AnyOperator precedence list, EndOfInput, literal/literal-set),
  node construction and memo map.  Identifier matchers accept bracket-quoted
  tokens only when the profile enables them.
- `engine.rs`: `parse`/`parse_bytes` (duckdb default) and
  `parse_with_profile`/`parse_bytes_with_profile` = normalize → tokenize →
  generated `match_Program` → full-consumption check → `validate_semantics`.
  Parse-tree helper functions and rule id lookup are shared.
- `checks.rs`: port of `runtime/src/checks.cpp` (ColumnDefinition type,
  INSERT ON CONFLICT/DEFAULT VALUES conflicts, FK actions, duplicate CTE names,
  parameter numbering, DISTINCT/ALL arguments, qualified UPDATE SET targets,
  SELECT target list, ExpressionStatement checks, window definitions/references
  and frame clause validation).  `validate_semantics_with_profile` applies the
  SQLite policy: skip the DuckDB PEGTransformer checks that SQLite's parser
  accepts as syntax (typeless columns, OR+ON CONFLICT, FK actions, duplicate
  CTE names, zero parameter numbers, DISTINCT/ALL arity, window checks), while
  keeping the qualified UPDATE SET target check because SQLite itself rejects
  it.  `validate_semantics` remains duckdb default.
- Runtime-only diagnostic addition: `ParseOutcome.offset` reports byte offsets
  (normalize/tokenizer/matcher errors, furthest token offset for generic syntax
  errors, `None` for semantic checks).  This does not change accept/reject or
  messages.

### `crates/parser` (`dendro-peg-rust-parser`)

Compiles both committed generated Rust modules via `include!`
(`generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs` and
`generated-rust/duckdb-v2.0.1-sqlite/duckdb_peg_parser.rs`), re-exports
`parse_sql`/`parse_sql_bytes`/`grammar_spec` (duckdb default) plus
`parse_sql_sqlite`/`parse_sql_bytes_sqlite`/`grammar_spec_sqlite`, and provides
the `peg-cli-rust` binary with the same modes/outputs/exit codes as
`cpp/peg_cli.cpp` including `--profile duckdb|sqlite`.

## 3. Runtimes

### C++ runtime (`runtime/`)

- `tokenize_sql` / `tokenize_sql_with_profile`: line-by-line port of
  `base_tokenizer.cpp` + `parser_tokenizer.cpp` (comments, quoted identifiers,
  strings/prefix strings/E-strings/dollar quotes, compound colon operators,
  operator trimming, `;` TERMINATOR tokens, `END_OF_INPUT` sentinel, token
  flags).  The profile config gates only the SQLite bracket-identifier state.
- `literal table`: sorted generated entries; ASCII-lowercase binary search
  (equivalent to DuckDB's case-insensitive `GrammarLiteralTable`).
- `normalize_sql`: UTF-8 validation (throws Parser Error on invalid input) +
  `StripUnicodeSpaces` port preserving byte offsets.
- `matchers.cpp`: exact special matcher behavior for all terminal overrides:
  - `Identifier` / `ReservedIdentifier` (suggestion-state masks; reserved variant
    skips keyword filter like upstream; profile-gated bracket-quoted acceptance)
  - `NumberLiteral` (dot/scientific rules, throws on duplicate scientific mark)
  - `StringLiteral` (prefixes, dollar-quoted, newline adjacent concatenation
    with block-comment exclusion)
  - `DottedName`, `OperatorLiteral` / `AnyOperatorLiteral` (special precedence
    list), `EndOfInput`.
- `engine.cpp`: `parse` (duckdb default) / `parse_with_profile` runs
  normalize → tokenize → generated `match_Program` → require full input
  consumption (`pos == tokens.size()`) → semantic checks; exposes parse-tree
  traversal helpers.
- `checks.cpp`: ports of observable DuckDB `PEGTransformer` ParserExceptions:
  ColumnDefinition type, INSERT ON CONFLICT/DEFAULT VALUES conflicts, FK actions,
  duplicate CTE names, parameter numbering, DISTINCT/ALL arguments, qualified
  UPDATE SET targets, SELECT target list, window definitions/references/in-window
  checks and frame clause validation, and CLI shell ExpressionStatement checks.
  `validate_semantics_with_profile` applies the same explicit SQLite policy as
  Rust; `validate_semantics` remains duckdb default.

The parse tree is built alongside recognition (Node kinds: RULE, LITERAL,
SEQUENCE, CHOICE, OPTIONAL, REPEAT, OPTIONAL_REPEAT, ATOM) with token spans;
checks traverse it with visited sets because packrat memoization can share
nodes.

### Rust runtime (`crates/runtime/`)

Direct port of the C++ runtime above, preserving the same tokenizer states,
flags, matcher edge cases, error order, check traversal, messages and profile
switches.  Parse tree nodes live in a `Vec<Node>` arena addressed by `NodeId`
(no pointers, no `unsafe`); parse errors are explicit `Result` values propagated
through the generated functions instead of exceptions.  `MatchState`
additionally tracks the furthest token reached so generic syntax errors can
report a deterministic byte offset (Rust diagnostic only).  Unit tests in each
module cover normalize/tokenizer/matchers/engine/checks and profile behavior;
`crates/parser` integration tests run both compiled generated parsers on sample
accept/reject cases, the 156-query DuckDB feature smoke corpus, the full SQLite
corpus when available, all new SQLite syntax families, SQLite 7 syntax-error
negatives, error offsets/messages and sqlite profile gates.

## 4. Profiles and generated artifacts

- `scripts/regen.sh` (re)generates all four committed trees deterministically
  (offline):
  - duckdb profile: `generated/duckdb-v2.0.1/` (C++) and
    `generated-rust/duckdb-v2.0.1/` (Rust) from pristine vendor +
    `grammar/cli-shell` (SQLite overlays are not loaded).
  - sqlite profile: `generated/duckdb-v2.0.1-sqlite/` (C++) and
    `generated-rust/duckdb-v2.0.1-sqlite/` (Rust) from pristine vendor +
    `grammar/cli-shell` + `grammar/overlays/sqlite-*.overlay`, with
    `--profile sqlite`.
  - `scripts/regen.sh --check` fails if any committed tree differs
    byte-for-byte.
- `scripts/build_cpp.sh` builds `build/peg-cli` from both generated C++ parsers
  and the shared runtime; `scripts/build_rust.sh` builds `build/peg-cli-rust`
  from the compiled Rust parser crate (both profiles included).  Both CLIs
  accept `--profile duckdb|sqlite` (default duckdb).
- `scripts/verify_fidelity.py --backend cpp|rust|both` verifies the duckdb
  profile against the unmodified DuckDB CLI on the 4628 corpus + 156 feature
  smoke and writes `reports/fidelity_4628.json` /
  `reports/fidelity_4628_rust.json`.
- `scripts/verify_sqlite_superset.py` verifies the sqlite profile (both
  backends) on all 4631 corpus rows (4624 legal / 7 syntax-error) + 156 smoke,
  checks the DuckDB baseline (default profile vs DuckDB CLI on 4628 + 156),
  computes gap resolution (789 → 0 legal gap), checks cross-backend verbose
  parity, and writes `reports/sqlite_superset_{cpp,rust,4628}.json`.
- Pristine library profile (no `cli-shell` overlay) can still be generated with
  `dendro-peg-codegen --grammar grammar/duckdb-v2.0.1 --backend cpp|rust --out <dir>`;
  note the unmodified CLI oracle always enables `ShellGrammarExtension` via
  `CALL add_grammar_extension('shell')`, hence the CLI-parity default.

## 5. Roadmap

- Phase 1 (done): vendor pristine grammar, Rust grammar compiler/validator,
  overlay mechanism, C++ codegen/runtime, parser-stage checks, CLI parity
  1:1 on 4628 corpus + 156 feature smoke, SQLite diff report, ADR.
- Phase 2 (done): Rust codegen backend sharing IR/tables, safe Rust runtime
  port, compiled generated Rust parser + CLI, deterministic dual-backend
  regeneration, 0-diff Rust fidelity report on 4628 + 156 smoke, tests covering
  codegen/runtime/parser.
- Phase 3 SQLite superset (done): thematic `grammar/overlays/sqlite-*.overlay`
  rules, keyword additions via keyword grammar rules, profile-gated bracket
  identifier lexer, profile-gated parser-stage semantic policies, generated
  C++/Rust sqlite parsers, dual-profile CLI (`--profile`), sqlite superset
  verification/reports, tests and docs (`docs/SQLITE-SUPERSET.md`).
- Remaining future work: SQLite/DuckDB AST/SQLStatement transformer output
  (golden AST oracle; currently recognition + parser-stage validation only),
  upstream DuckDB upgrade automation, optional SQL execution adapter/dialect
  integration.

# Architecture and roadmap

## 1. Pipeline

```
grammar/duckdb-v2.0.1/{statements/*.gram,keywords/*.list}   (pristine vendor, MIT)
                  │
                  ▼  crates/grammar::loader
   build combined grammar text (byte-identical to DuckDB inline_grammar.py output)
                  │
                  ▼  crates/grammar::grammar  (port of DuckDB PEGParser::ParseRules)
   PEG AST: rules / ordered choice / sequence / ? * + / ! / macros / regex tokens
                  │
                  ▼  crates/grammar::keyword + loader validations
   duplicate/undefined/unused checks, keyword lists validation,
   keyword maps derived from keyword rules, case-insensitive literal table
                  │
                  ▼  crates/grammar::overlay
   explicit .overlay directives (add/replace rule or choice) — e.g. grammar/cli-shell
                  │
                  ▼  crates/grammar::expand
   expand List(D)/Parens(D), reachability from Program, terminal override split
                  │
                  ▼  crates/codegen (Backend trait)
   ├─ C++ backend  → generated/duckdb-v2.0.1/duckdb_peg_parser.{hpp,cpp} + runtime/ (C++17)
   └─ Rust backend → generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs + crates/runtime + crates/parser
                  │
                  ▼  runtime (two faithful ports of the same DuckDB semantics)
   normalize/tokenizer → atomic special matchers → PEG engine (packrat + parse tree)
   → parser-stage semantic checks (DuckDB PEGTransformer ParserExceptions)
                  │
                  ▼
   cpp/peg_cli.cpp (build/peg-cli)       crates/parser/src/bin/peg-cli-rust.rs (build/peg-cli-rust)
```

The generated parsers never read `.gram` files at runtime and contain no
hand-written SQL recognition branches; all syntax acceptance comes from the
compiled grammar IR.  Both runtimes contain ports of DuckDB's tokenizer and
atomic matchers plus the generic PEG engine and parser-stage checks, with
source attribution in each file header.  The C++ runtime and generated parser
remain the bootstrap/oracle implementation; the Rust backend and runtime are
verified against the same unmodified DuckDB CLI and against the C++ runtime.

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
  `DefaultKeywordMaps::GetIdentifierMask`.
- `overlay.rs`: explicit `.overlay` directives mirroring DuckDB
  `GrammarChange` operations; see `docs/ADR-grammar-rule-compat.md`.
- `expand.rs`: expands parameterized rules (`List(D)`, `Parens(D)`) with
  DuckDB's caller-environment/count checks and computes reachability.

### `crates/codegen` (`dendro-peg-codegen`)

- `backend.rs`: `Backend` trait and `GeneratedFile`; the codegen binary uses
  `BackendKind::{Cpp, Rust}` and both are implemented.
- `cpp.rs`: emits `duckdb_peg_parser.cpp/.hpp` and `inlined_grammar.gram`.
  Each non-override rule/expression node becomes a static C++ function; choice
  over literals is compressed into a sorted literal-id set; rules with the
  DuckDB packrat memoized names (`Expression`, `TableRef`, `ParensTableRef`,
  `Identifier`, `ColId`, `CatalogQualification`, `SchemaQualification`,
  `ReservedSchemaQualification`) get a memo wrapper; terminal overrides call
  runtime atomic matchers.
- `rust.rs`: emits `duckdb_peg_parser.rs` and `inlined_grammar.gram` using the
  same `collect_rules` reachability walk, `expand_rule`, `LiteralTable`,
  `KeywordMaps` and terminal overrides as the C++ backend.  Generated rule and
  expression functions return `Result<Option<NodeId>, ParseError>` (explicit
  error propagation replaces C++ `ParseError` exceptions), use
  `MatchState<'_>` (arena `NodeId` parse tree, packrat memo, token matcher
  state), the same sorted literal-id sets, the same memoized rule set and the
  same terminal-override calls.  Literal and rule-name tables are static arrays
  (`K_LITERALS`, `K_RULE_NAMES`, `K_GRAMMAR_SPEC`); `parse_sql(&str)` and
  `parse_sql_bytes(&[u8])` call the shared Rust engine.
- `overrides.rs`: port of `ParsedGrammar::BuildTerminalRuleOverrides` and
  `MatcherFactory` suggestion states.
- `bin/dendro-peg-codegen.rs`: CLI with `--grammar`, repeated `--overlay`,
  `--out`, `--backend cpp|rust`, `--check` (byte-for-byte reproduction check).

### `crates/runtime` (`dendro-peg-runtime`)

Pure-std, `#![forbid(unsafe_code)]` port of `runtime/src/*.cpp`; no runtime
file IO.  Modules mirror the C++ files:

- `types.rs`: `ParseError`/`ParseOutcome`, token/literal/grammar-spec types,
  `Node`/`NodeId` arena tree, keyword flags and `SuggestionState`.
- `normalize.rs`: UTF-8 validator (same invalid-position / byte-mismatch
  classification as the C++/utf8proc port) and `StripUnicodeSpaces` with
  byte-length-preserving space replacement, ported control flow included.
- `tokenizer.rs`: byte-for-byte port of the DuckDB parser tokenizer states
  (keywords, quoted identifiers, strings/prefix/E-strings/dollar quotes,
  nested block comments, compound colon operators, operator trimming,
  `;` TERMINATOR, `END_OF_INPUT`, token flags, literal-table lookup).
- `matchers.rs`: `MatchState` and all atomic matchers (Identifier /
  ReservedIdentifier suggestion-state masks, NumberLiteral incl. duplicate
  scientific error, StringLiteral prefixes/dollar/continuation, DottedName,
  Operator/AnyOperator precedence list, EndOfInput, literal/literal-set),
  node construction and memo map.
- `engine.rs`: `parse`/`parse_bytes` = normalize → tokenize → generated
  `match_Program` → full-consumption check → `validate_semantics`; parse-tree
  helper functions and rule id lookup.
- `checks.rs`: port of `runtime/src/checks.cpp` (ColumnDefinition type,
  INSERT ON CONFLICT/DEFAULT VALUES conflicts, FK actions, duplicate CTE names,
  parameter numbering, DISTINCT/ALL arguments, qualified UPDATE SET targets,
  SELECT target list, ExpressionStatement checks, window definitions/references
  and frame clause validation).
- Runtime-only diagnostic addition: `ParseOutcome.offset` reports byte offsets
  (normalize/tokenizer/matcher errors, furthest token offset for generic syntax
  errors, `None` for semantic checks).  This does not change accept/reject or
  messages.

### `crates/parser` (`dendro-peg-rust-parser`)

Compiles the committed `generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs`
via `include!` (so `cargo build` / `cargo test --offline` always compile and
run generated Rust code, not just text assertions), re-exports
`parse_sql`/`parse_sql_bytes`/`grammar_spec`, and provides the `peg-cli-rust`
binary with the same modes/outputs/exit codes as `cpp/peg_cli.cpp`.

## 3. Runtimes

### C++ runtime (`runtime/`)

- `tokenize_sql`: line-by-line port of `base_tokenizer.cpp` +
  `parser_tokenizer.cpp` (comments, quoted identifiers, strings/prefix
  strings/E-strings/dollar quotes, compound colon operators, operator trimming,
  `;` TERMINATOR tokens, `END_OF_INPUT` sentinel, token flags).
- `literal table`: sorted generated entries; ASCII-lowercase binary search
  (equivalent to DuckDB's case-insensitive `GrammarLiteralTable`).
- `normalize_sql`: UTF-8 validation (throws Parser Error on invalid input) +
  `StripUnicodeSpaces` port preserving byte offsets.
- `matchers.cpp`: exact special matcher behavior for all terminal overrides:
  - `Identifier` / `ReservedIdentifier` (suggestion-state masks; reserved variant
    skips keyword filter like upstream)
  - `NumberLiteral` (dot/scientific rules, throws on duplicate scientific mark)
  - `StringLiteral` (prefixes, dollar-quoted, newline adjacent concatenation
    with block-comment exclusion)
  - `DottedName`, `OperatorLiteral` / `AnyOperatorLiteral` (special precedence
    list), `EndOfInput`.
- `engine.cpp`: `parse()` runs normalize → tokenize → generated `match_Program`
  → require full input consumption (`pos == tokens.size()`) → semantic checks;
  exposes parse-tree traversal helpers.
- `checks.cpp`: ports of observable DuckDB `PEGTransformer` ParserExceptions:
  ColumnDefinition type, INSERT ON CONFLICT/DEFAULT VALUES conflicts, FK actions,
  duplicate CTE names, parameter numbering, DISTINCT/ALL arguments, qualified
  UPDATE SET targets, SELECT target list, window definitions/references/in-window
  checks and frame clause validation, and CLI shell ExpressionStatement checks.
  These run only after the grammar matcher accepts; they are grammar-independent
  policies and are the places future dialect modes should gate.

The parse tree is built alongside recognition (Node kinds: RULE, LITERAL,
SEQUENCE, CHOICE, OPTIONAL, REPEAT, OPTIONAL_REPEAT, ATOM) with token spans;
checks traverse it with visited sets because packrat memoization can share
nodes.

### Rust runtime (`crates/runtime/`)

Direct port of the C++ runtime above, preserving the same tokenizer states,
flags, matcher edge cases, error order, check traversal and messages.  Parse
tree nodes live in a `Vec<Node>` arena addressed by `NodeId` (no pointers, no
`unsafe`); parse errors are explicit `Result` values propagated through the
generated functions instead of exceptions, while matcher/check behavior is the
same.  `MatchState` additionally tracks the furthest token reached so generic
syntax errors can report a deterministic byte offset (Rust diagnostic only).
Unit tests in each module cover normalize/tokenizer/matchers/engine/checks;
`crates/parser` integration tests run the compiled generated parser on sample
accept/reject cases, the 156-query feature smoke corpus, the full 4628-query
SQLite corpus when available, and error offset/message cases.

## 4. Profiles and generated artifacts

- `scripts/regen.sh` (re)generates both `generated/duckdb-v2.0.1/` (C++) and
  `generated-rust/duckdb-v2.0.1/` (Rust) from pristine vendor +
  `grammar/cli-shell` + `grammar/overlays`.  `scripts/regen.sh --check` fails if
  either committed tree differs byte-for-byte (deterministic/offline).
- `scripts/build_cpp.sh` builds `build/peg-cli`; `scripts/build_rust.sh` builds
  `build/peg-cli-rust` via `cargo build --offline --release -p
  dendro-peg-rust-parser`.
- `scripts/verify_fidelity.py --backend cpp|rust|both` verifies generated
  parsers against the unmodified DuckDB CLI on the 4628 corpus + 156 feature
  smoke and writes `reports/fidelity_4628.json` / `reports/fidelity_4628_rust.json`.
- Pristine library profile (no `cli-shell` overlay) can be generated with
  `dendro-peg-codegen --grammar grammar/duckdb-v2.0.1 --backend cpp|rust --out <dir>`;
  note the unmodified CLI oracle always enables `ShellGrammarExtension` via
  `CALL add_grammar_extension('shell')`, hence the CLI-parity default.
- Future SQLite profile: apply `grammar/overlays/sqlite-*.overlay`; see ADR for
  invariants and dual-oracle gates.

## 5. Roadmap

- Phase 1 (done): vendor pristine grammar, Rust grammar compiler/validator,
  overlay mechanism, C++ codegen/runtime, parser-stage checks, CLI parity
  1:1 on 4628 corpus + 156 feature smoke, SQLite diff report, ADR.
- Phase 2 (Rust backend/runtime done): Rust codegen backend sharing IR/tables,
  safe Rust runtime port, compiled generated Rust parser + CLI, deterministic
  dual-backend regeneration, 0-diff Rust fidelity report on 4628 + 156 smoke,
  tests covering codegen/runtime/parser.  Remaining Phase 2 items: AST/
  transformer output (match DuckDB AST behavior, golden AST oracle), profile
  build/CLI selection, SQLite overlay rules from `docs/DUCKDB-SQLITE-DIFF.md`
  priorities (typeless columns first as semantic policy, then table options/
  STRICT/AUTOINCREMENT, triggers, pragma, bracket identifiers lexer profile,
  ordered-choice conflict tests).
- Phase 3: upstream DuckDB upgrade automation (vendor update → combined hash
  → rebase overlays → dual oracle → gap golden), optional SQL execution
  adapter/dialect-level integration.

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
   C++ backend: generated/*.cpp functions + literal/rule tables
   Rust backend: reserved for phase 2 (same IR + pipeline)
                  │
                  ▼  runtime/ (C++17)
   tokenizer port -> atomic special matchers -> PEG engine (packrat + parse tree)
   -> parser-stage semantic checks (DuckDB PEGTransformer ParserExceptions)
                  │
                  ▼
   cpp/peg_cli.cpp  (--query / --stdin / --stdin-verbose)
```

The generated parser never reads `.gram` files at runtime and contains no
hand-written SQL recognition branches; all syntax acceptance comes from the
compiled grammar IR.  The runtime contains ports of DuckDB's tokenizer and
atomic matchers plus the generic PEG engine, with source attribution in each
file header.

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
  `BackendKind::{Cpp, Rust}`.  `Rust` currently returns an explicit error
  explaining it is reserved for phase 2.
- `cpp.rs`: emits `duckdb_peg_parser.cpp/.hpp` and `inlined_grammar.gram`.
  Each non-override rule/expression node becomes a static C++ function; choice
  over literals is compressed into a sorted literal-id set; rules with the
  DuckDB packrat memoized names (`Expression`, `TableRef`, `ParensTableRef`,
  `Identifier`, `ColId`, `CatalogQualification`, `SchemaQualification`,
  `ReservedSchemaQualification`) get a memo wrapper; terminal overrides call
  runtime atomic matchers.
- `overrides.rs`: port of `ParsedGrammar::BuildTerminalRuleOverrides` and
  `MatcherFactory` suggestion states.
- `bin/dendro-peg-codegen.rs`: CLI with `--grammar`, repeated `--overlay`,
  `--out`, `--backend`, `--check` (byte-for-byte reproduction check).

### Phase 2: adding a Rust backend

The IR and all compilation steps are backend-independent.  To add a Rust
backend:

1. Add `crates/codegen/src/rust.rs` implementing `Backend` using the same
   `expand_rule` / reachability walk / `LiteralTable` / `KeywordMaps` from
   `dendro-peg-grammar`.  Emit Rust rule functions returning a parse-tree node
   with the same `MatchState` semantics (ordered choice, greedy repeats,
   restore on failure, memoized rule ids, atomic matchers) and the same
   generated literal/rule-name tables.
2. Port `runtime/src/*.cpp` tokenizer/matchers/engine/checks to a Rust runtime
   crate (the C++ files are direct ports of DuckDB source and serve as the
   executable specification; keep identical token flags, literal equality,
   code-point handling, override list, and semantic checks).
3. Add a `BackendKind::Rust` test path that compiles/runs `rustc` on generated
   code and runs the same fidelity suite; the golden check should compare both
   backends against DuckDB CLI.
4. Wire the CLI (`--backend rust --out generated-rust/duckdb-v2.0.1`) and keep
   `scripts/regen.sh --check` deterministic.  The C++ backend remains the
   bootstrap oracle while both share the same Rust grammar compiler/IR.

## 3. Runtime (`runtime/`)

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

## 4. Profiles and generated artifacts

- `scripts/regen.sh` (re)generates `generated/duckdb-v2.0.1/` from
  pristine vendor + `grammar/cli-shell` + `grammar/overlays`.
  `scripts/regen.sh --check` fails if committed files differ.
- Pristine library profile (no `cli-shell` overlay) can be generated with
  `dendro-peg-codegen --grammar grammar/duckdb-v2.0.1 --out <dir>`; note the
  unmodified CLI oracle always enables `ShellGrammarExtension` via
  `CALL add_grammar_extension('shell')`, hence the CLI-parity default.
- Future SQLite profile: apply `grammar/overlays/sqlite-*.overlay`; see ADR for
  invariants and dual-oracle gates.

## 5. Roadmap

- Phase 1 (done): vendor pristine grammar, Rust grammar compiler/validator,
  overlay mechanism, C++ codegen/runtime, parser-stage checks, CLI parity
  1:1 on 4628 corpus + 156 feature smoke, SQLite diff report, ADR.
- Phase 2: AST/transformer output (match DuckDB AST behavior, golden AST
  oracle), Rust backend, profile build/CLI selection, SQLite overlay rules
  from `docs/DUCKDB-SQLITE-DIFF.md` priorities (typeless columns first as
  semantic policy, then table options/STRICT/AUTOINCREMENT, triggers, pragma,
  bracket identifiers lexer profile, ordered-choice conflict tests).
- Phase 3: upstream DuckDB upgrade automation (vendor update → combined hash
  → rebase overlays → dual oracle → gap golden), optional SQL execution
  adapter/dialect-level integration.

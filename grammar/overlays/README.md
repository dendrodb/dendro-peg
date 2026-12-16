# SQLite compatibility overlays

Explicit PEG `.overlay` files implementing the SQLite superset profile on top
of the pristine DuckDB v2.0.1 grammar plus `grammar/cli-shell/`.  They are
loaded **only** by the `sqlite` profile (`dendro-peg-codegen --overlay
grammar/cli-shell --overlay grammar/overlays --profile sqlite`); the `duckdb`
profile never loads this directory.

Overlay format and compatibility invariants/upgrade process are defined in
`docs/ADR-grammar-rule-compat.md`; the implemented profile inventory,
lexer/policy gates and known limitations are in `docs/SQLITE-SUPERSET.md`.

Files (applied in filename order):

- `sqlite-0100-identifiers-keywords.overlay` — keyword-grammar additions
  (`TRUE`/`FALSE`/`BINARY` as column-name keywords, `ANY` as type-name keyword),
  single-quoted column definitions and `ColId` strings.
- `sqlite-0200-table-constraints.overlay` — `STRICT`/`WITHOUT ROWID` table
  options, `AUTOINCREMENT`, column/table `PRIMARY KEY`/`UNIQUE`/`NOT NULL`
  sort/collate/conflict suffixes, bare `CONSTRAINT name`, FK `MATCH`/
  `DEFERRABLE INITIALLY` clauses.
- `sqlite-0300-conflict-upsert.overlay` — `INSERT OR <action>` (FAIL/ABORT/
  ROLLBACK via `SqliteConflictAction`), repeated `ON CONFLICT` clauses and
  conflict-target expressions/qualified columns/`COLLATE`/`NULLS FIRST|LAST`.
- `sqlite-0400-update.overlay` — `UPDATE OR <action>` (optional `OrAction`
  after `UPDATE`).
- `sqlite-0500-pragma.overlay` — PRAGMA RHS `ON`/`OFF` keyword values (kept in
  PRAGMA context so `JOIN ... ON`/`ON CONFLICT` paths are unaffected).
- `sqlite-0600-select.overlay` — `INDEXED BY`/`NOT INDEXED` table hints,
  JOIN without `ON`/`USING`, generalized `IS <expr>`/`IS NOT <expr>`, and
  schema-qualified `CREATE INDEX` names.
- `sqlite-0700-triggers-transactions.overlay` — SQLite trigger `WHEN` and
  `BEGIN ... ; END` bodies, plus `SAVEPOINT`/`RELEASE`/`ROLLBACK TO`
  statements (with `inner`/`outer` savepoint names).

Keyword changes use the same keyword grammar rules (`UnreservedKeyword`,
`ColumnNameKeyword`, `TypeNameKeyword`, ...) so keyword maps/literal flags are
derived by the normal pipeline.  Lexer/parser-stage profile switches are in the
C++/Rust runtimes (`PROFILE_CONFIGS` / `ProfileConfig`), not overlay files.

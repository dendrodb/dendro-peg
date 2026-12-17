//! Integration tests that compile and run the generated Rust parser (included
//! by the `dendro-peg-rust-parser` crate) on sample SQL, feature smoke queries,
//! the SQLite corpus when available, and error-position cases.

use dendro_peg_rust_parser::{
    parse_sql, parse_sql_bytes, parse_sql_bytes_sqlite, parse_sql_sqlite,
};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

#[test]
fn generated_rust_parser_accepts_and_rejects_sample_cases() {
    let cases: &[(&str, bool)] = &[
        ("SELECT 1", true),
        ("CREATE TABLE t (a INTEGER, b VARCHAR)", true),
        ("PIVOT tbl ON y IN ('a', 'b') USING sum(x)", true),
        (
            "SELECT a, sum(b) FROM t GROUP BY a QUALIFY row_number() OVER (PARTITION BY a ORDER BY b) = 1",
            true,
        ),
        ("FROM t SELECT a, b", true),
        ("SELECT * EXCLUDE (a, b) KEYS FROM t", true),
        ("SELECT * EXCLUDE (a, b) FROM t", true),
        ("SELECT * REPLACE (a + 1 AS a) RENAME (b AS c) FROM t", true),
        ("SELECT list_transform([1,2,3], x -> x + 1)", true),
        ("SELECT f(a := 1, b => 2)", true),
        ("COPY (SELECT * FROM t) TO 'out.parquet' (FORMAT PARQUET)", true),
        ("EXPORT DATABASE 'dir' (FORMAT PARQUET)", true),
        ("SELECT 'abc'\n'def'", true),
        ("SELECT $$dollar quoted$$", true),
        ("SELECT * FROM t WHERE a <=> b", true),
        ("1 + 1", true),
        ("tbl", true),
        ("CREATE TABLE t(a)", false),
        (
            "INSERT OR IGNORE INTO u VALUES (1) ON CONFLICT(id) DO NOTHING",
            false,
        ),
        ("CREATE TABLE t (a REFERENCES p(id) ON DELETE CASCADE)", false),
        (
            "WITH t AS (SELECT 1), t AS (SELECT 2) SELECT * FROM t",
            false,
        ),
        ("SELECT ?0", false),
        ("SELECT FROM t", false),
        ("SELECT", false),
        ("SELECT sum(1) OVER nonexistent FROM t", false),
        (
            "SELECT sum(1) OVER w FROM t WINDOW w AS (), w AS ()",
            false,
        ),
        (
            "SELECT sum(1) OVER (PARTITION BY count(*) OVER()) FROM t",
            false,
        ),
        ("SELECT count(distinct) FROM t", false),
        (
            "INSERT INTO bad VALUES (1) ON CONFLICT(a) DO UPDATE SET excluded.b = 1",
            false,
        ),
        ("a,b", false),
        ("a.b.c.d", false),
        ("SELECT 'unterminated", false),
        ("SELECT \"\"", false),
        ("SELECT 1 /* unterminated", false),
        ("SELECT 1e5e6", false),
        ("SELECT 1; garbage", true),
        ("SELECT 1; SELECT", false),
        ("SELEC 1", false),
    ];
    for (query, expected) in cases {
        let outcome = parse_sql(query);
        assert_eq!(
            outcome.accepted, *expected,
            "unexpected result for {:?}: {:?}",
            query, outcome
        );
    }
}

#[test]
fn generated_rust_parser_reports_duckdb_error_offsets_and_messages() {
    let outcome = parse_sql_bytes(b"SELECT \xFF");
    assert!(!outcome.accepted);
    assert!(outcome.syntax_error);
    assert_eq!(outcome.offset, Some(7));
    assert!(outcome.message.contains("byte sequence mismatch"));

    let outcome = parse_sql("SELECT /* unterminated");
    assert!(!outcome.accepted);
    assert_eq!(outcome.offset, Some(7));
    assert!(outcome
        .message
        .starts_with("unterminated /* comment at or near"));

    let outcome = parse_sql("SELECT \"\"");
    assert!(!outcome.accepted);
    assert_eq!(outcome.offset, Some(7));
    assert_eq!(outcome.message, "zero-length delimited identifier");

    let outcome = parse_sql("SELECT 'unterminated");
    assert!(!outcome.accepted);
    assert_eq!(outcome.offset, Some(7));
    assert_eq!(outcome.message, "unterminated string literal");

    let outcome = parse_sql("SELECT 1e5e6");
    assert!(!outcome.accepted);
    assert_eq!(outcome.offset, Some(7));
    assert_eq!(outcome.message, "Already found scientific notation");

    let outcome = parse_sql("NOT A QUERY )");
    assert!(!outcome.accepted);
    assert!(outcome.syntax_error);
    assert_eq!(outcome.message, "syntax error");
    assert!(outcome.offset.is_some());

    // Semantic (parser-stage) checks reject after the grammar accepted; this
    // one reports the same message as the C++ runtime and has no parse offset.
    let outcome = parse_sql("CREATE TABLE t(a)");
    assert!(!outcome.accepted);
    assert_eq!(outcome.offset, None);
    assert_eq!(
        outcome.message,
        "Column a must have a type or be defined as a GENERATED column."
    );
}

#[test]
fn generated_rust_parser_accepts_all_feature_smoke_statements() {
    let smoke_path = repo_root().join("tests/duckdb_feature_smoke.txt");
    let text = std::fs::read_to_string(&smoke_path).expect("read smoke corpus");
    let mut count = 0usize;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        count += 1;
        let outcome = parse_sql(line);
        assert!(
            outcome.accepted,
            "smoke statement rejected: {:?}: {:?}",
            line, outcome
        );
    }
    assert_eq!(count, 156);
}

#[test]
fn generated_rust_parser_matches_corpus_classification_when_available() {
    // The SQLite corpus lives in the sibling dendro-parse repository; skip
    // cleanly if the checkout is not present (CI/standalone checkouts).
    let root = repo_root();
    let parent = root.parent().expect("repo parent");
    let candidates = [
        parent.join("dendro-parse/tests/corpus"),
        parent.join("dendro-db/dendro-parse/tests/corpus"),
    ];
    let Some(corpus_dir) = candidates
        .into_iter()
        .find(|dir| dir.join("sqlite_compat.txt").exists())
    else {
        eprintln!("SKIP corpus test: SQLite corpus checkout not found");
        return;
    };
    let mut compat_total = 0usize;
    let mut compat_rejected = 0usize;
    for raw in std::fs::read_to_string(corpus_dir.join("sqlite_compat.txt"))
        .unwrap()
        .lines()
    {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let sql = if let Some((sql, _)) = line.rsplit_once(" # ") {
            sql.trim()
        } else {
            line
        };
        compat_total += 1;
        let outcome = parse_sql(sql);
        if !outcome.accepted {
            assert!(!outcome.message.is_empty());
            compat_rejected += 1;
        }
    }
    assert_eq!(compat_total, 2234);
    assert_eq!(compat_rejected, 382);

    let regress_text =
        std::fs::read_to_string(corpus_dir.join("sqlite_regress_sample.json")).unwrap();

    fn json_unescape(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('b') => out.push('\u{0008}'),
                Some('f') => out.push('\u{000c}'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(cp) {
                            out.push(ch);
                        }
                    }
                }
                Some(other) => out.push(other),
                None => break,
            }
        }
        out
    }

    fn parse_field(value: &str) -> String {
        let trimmed = value.trim().trim_end_matches(',').trim();
        let inner = trimmed
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(trimmed);
        json_unescape(inner)
    }

    let mut regress_total = 0usize;
    let mut regress_rejected = 0usize;
    let mut current_sql: Option<String> = None;
    for raw_line in regress_text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("\"sql\":") {
            current_sql = Some(parse_field(rest));
        } else if let Some(rest) = line.strip_prefix("\"verdict\":") {
            let verdict = parse_field(rest);
            if let Some(sql) = current_sql.take() {
                if verdict == "syntax-error" {
                    continue;
                }
                regress_total += 1;
                if !parse_sql(&sql).accepted {
                    regress_rejected += 1;
                }
            }
        }
    }
    assert_eq!(regress_total, 2394);
    assert_eq!(regress_rejected, 407);
}

#[test]
fn generated_rust_parser_sqlite_profile_accepts_extensions_and_rejects_invalid() {
    let accepted_cases: &[&str] = &[
        // DuckDB SQL remains accepted.
        "SELECT 1",
        "SELECT a, sum(b) FROM t GROUP BY a QUALIFY row_number() OVER (PARTITION BY a ORDER BY b) = 1",
        "FROM t SELECT a, b",
        "PIVOT tbl ON y IN ('a', 'b') USING sum(x)",
        "SELECT list_transform([1,2,3], x -> x + 1)",
        "SELECT [1, 2, 3][1:2]",
        "CREATE TABLE t (a INT[], b STRUCT(x INT), c MAP(VARCHAR, INT))",
        // Parser-stage SQLite policies.
        "CREATE TABLE t(a)",
        "CREATE TABLE t (a, b, PRIMARY KEY (a))",
        "CREATE TABLE t (a REFERENCES p(id) ON DELETE CASCADE)",
        "CREATE TABLE t (a INT REFERENCES p(id) ON DELETE SET NULL)",
        "WITH t AS (SELECT 1), t AS (SELECT 2) SELECT * FROM t",
        "SELECT ?0",
        "INSERT OR IGNORE INTO u VALUES (1) ON CONFLICT(id) DO NOTHING",
        "INSERT OR REPLACE INTO u VALUES (1) ON CONFLICT(id) DO UPDATE SET n = 1",
        "SELECT max(price) OVER (PARTITION BY count(*) OVER()) FROM products",
        "SELECT sum(price) OVER nonexistent FROM products",
        "SELECT name, sum(price) OVER w FROM products WINDOW w AS (), w AS ()",
        "SELECT count(distinct) OVER () FROM t",
        // Table definitions / constraints / options.
        "CREATE TABLE t (id INTEGER, name TEXT) STRICT",
        "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, v INT) WITHOUT ROWID",
        "CREATE TABLE t (a INT, b TEXT) WITHOUT ROWID, STRICT",
        "CREATE TABLE t (a INT, b TEXT NOT NULL ON CONFLICT IGNORE) STRICT",
        "CREATE TABLE t (a INT PRIMARY KEY DESC, b UNIQUE ON CONFLICT REPLACE)",
        "CREATE TABLE t (a INT PRIMARY KEY ON CONFLICT IGNORE AUTOINCREMENT)",
        "CREATE TABLE t (a INT, PRIMARY KEY(a COLLATE NOCASE DESC), UNIQUE(a DESC))",
        "CREATE TABLE t (a INT, FOREIGN KEY(a) REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE t (a INT, b TEXT COLLATE BINARY)",
        "CREATE TABLE t (a ANY) STRICT",
        "CREATE TABLE t (true INTEGER, false INTEGER, PRIMARY KEY (true, false))",
        "CREATE TABLE true (id INTEGER, value TEXT)",
        "CREATE TABLE false (id INTEGER, true TEXT)",
        "INSERT INTO true (id, value) VALUES (1, true) RETURNING id, true",
        "INSERT INTO false (id, true) VALUES (1, false) RETURNING id, false",
        "create table ''('' INTEGER) strict",
        "CREATE TABLE t ( a INTEGER CONSTRAINT c PRIMARY KEY, b, d CONSTRAINT e )",
        "CREATE TABLE t( a INTEGER CONSTRAINT c PRIMARY KEY, b CONSTRAINT d )",
        "CREATE TABLE t (a INT, b TEXT) STRICT",
        // Triggers / transaction savepoints.
        "CREATE TRIGGER audit AFTER DELETE ON parents BEGIN INSERT INTO audit VALUES(old.id); END",
        "CREATE TRIGGER tr BEFORE UPDATE OF a ON t BEGIN UPDATE t SET a = a + 1 WHERE a = NEW.a; END",
        "CREATE TRIGGER tr BEFORE UPDATE ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER tr BEFORE UPDATE ON t WHEN NEW.a > 0 BEGIN INSERT INTO log VALUES (1); END",
        "SAVEPOINT inner",
        "SAVEPOINT outer",
        "RELEASE inner",
        "RELEASE SAVEPOINT outer",
        "ROLLBACK TO inner",
        "ROLLBACK TRANSACTION TO SAVEPOINT outer",
        // PRAGMA / UPDATE OR / INSERT OR FAIL.
        "PRAGMA foreign_keys = ON",
        "PRAGMA foreign_keys=ON",
        "PRAGMA journal_mode='MVCC'",
        "PRAGMA wal_checkpoint(TRUNCATE)",
        "UPDATE OR IGNORE t SET id = 2 WHERE id = 1",
        "UPDATE OR REPLACE t SET a = 7, b = NULL",
        "INSERT OR FAIL INTO t(id, a) VALUES(1, 99) ON CONFLICT(id) DO UPDATE SET id = 2 WHERE a < '2'",
        // ON CONFLICT targets and chaining.
        "INSERT INTO t VALUES (1) ON CONFLICT(name COLLATE NOCASE) DO UPDATE SET v = 1",
        "INSERT INTO t VALUES (1) ON CONFLICT(name COLLATE BINARY) DO UPDATE SET v = 1",
        "INSERT INTO t VALUES (1) ON CONFLICT(lower(name)) DO UPDATE SET v = 1",
        "INSERT INTO t VALUES (1) ON CONFLICT(qt.a) DO UPDATE SET v = 1",
        "INSERT INTO t VALUES (1) ON CONFLICT(main.dq.a) DO UPDATE SET v = 1",
        "INSERT INTO t VALUES (1) ON CONFLICT(a NULLS FIRST) DO NOTHING",
        "INSERT INTO t VALUES (1) ON CONFLICT(a) DO UPDATE SET b = 1 ON CONFLICT(b) DO NOTHING ON CONFLICT DO UPDATE SET c = 1",
        // FROM/JOIN/INDEXED BY/IS/qualified names.
        "SELECT id FROM t INDEXED BY t_idx WHERE id > 0",
        "SELECT * FROM t NOT INDEXED",
        "SELECT * FROM a JOIN b WHERE a.id = b.id",
        "SELECT * FROM a LEFT JOIN b AS w WHERE 1",
        "SELECT * FROM (SELECT 1) JOIN (SELECT x WHERE EXISTS (SELECT 1))",
        "SELECT * FROM t JOIN t2 AS w",
        "SELECT null is (1 / 0), (1 / 0) is not null",
        "CREATE INDEX temp.temp_items_value ON temp_items(value)",
        "CREATE INDEX aux.i2 ON t2 ((main.t2.b + 1))",
        "CREATE UNIQUE INDEX t_x ON t (x COLLATE BINARY)",
        // Bracket identifiers (SQLite lexer profile).
        "SELECT [col one] FROM v_vb",
        "select `users`.id from [users] where users.[id] = 5",
        "select \"users\".`id` from users where `users`.[id] = 5",
        "select u.first_name from users u join [products] p using(`id`)",
        "CREATE VIEW v_vb([col one]) AS SELECT a FROM t_vb",
    ];
    for query in accepted_cases {
        let outcome = parse_sql_sqlite(query);
        assert!(outcome.accepted, "sqlite profile rejected {:?}: {:?}", query, outcome);
    }

    // All seven SQLite syntax-error corpus rows (compat 4 + regress 3) must
    // stay rejected.
    let invalid_cases: &[&str] = &[
        "CREATE TABLE test8 (id INT PRIMARY KEY, name TEXT) STRICT INSERT INTO test8 VALUES(NULL, 'test')",
        "CREATE TABLE t (a PRIMARY KEY INTEGER, b UNIQUE)",
        "CREATE TYPE dbl BASE integer DECODE value * 2",
        "INSERT INTO bad VALUES (1,'y') ON CONFLICT(a) DO UPDATE SET excluded.b = 'z'",
        "CREATE TABLE test8 (id INT PRIMARY KEY, name TEXT) STRICT INSERT INTO test8 VALUES(NULL, 'test')",
        "CREATE TABLE t (a PRIMARY KEY INTEGER, b UNIQUE)",
        "CREATE TABLE t (a PRIMARY KEY INTEGER, b UNIQUE)",
    ];
    assert_eq!(invalid_cases.len(), 7);
    for query in invalid_cases {
        let outcome = parse_sql_sqlite(query);
        assert!(!outcome.accepted, "sqlite profile accepted invalid {:?}", query);
    }
    // SQLite also rejects qualified UPDATE SET targets.
    assert!(!parse_sql_sqlite("UPDATE t SET excluded.b = 1").accepted);
    // The DuckDB profile keeps its original parser-stage checks and syntax.
    assert!(!parse_sql("CREATE TABLE t(a)").accepted);
    assert!(!parse_sql("PRAGMA foreign_keys = ON").accepted);
    assert!(!parse_sql("CREATE TABLE t (a INT) STRICT").accepted);
    assert!(!parse_sql("SELECT [col one] FROM v_vb").accepted);
    assert_eq!(
        parse_sql_sqlite("SELECT [1, 2, 3][1:2]").accepted,
        true
    );
    // Byte-oriented entry point uses the same profile behaviour.
    assert!(parse_sql_bytes_sqlite(b"CREATE TABLE [t] ([a one])").accepted);
}

#[test]
fn generated_rust_parser_sqlite_profile_accepts_smoke_and_corpus() {
    let root = repo_root();
    let smoke_path = root.join("tests/duckdb_feature_smoke.txt");
    let text = std::fs::read_to_string(&smoke_path).expect("read smoke corpus");
    let mut count = 0usize;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        count += 1;
        let outcome = parse_sql_sqlite(line);
        assert!(
            outcome.accepted,
            "sqlite profile rejected smoke statement: {:?}: {:?}",
            line, outcome
        );
    }
    assert_eq!(count, 156);

    // Full SQLite corpus when the sibling checkout is available:
    // all 4624 legal rows accepted, all 7 syntax-error rows rejected.
    let parent = root.parent().expect("repo parent");
    let candidates = [
        parent.join("dendro-parse/tests/corpus"),
        parent.join("dendro-db/dendro-parse/tests/corpus"),
    ];
    let Some(corpus_dir) = candidates
        .into_iter()
        .find(|dir| dir.join("sqlite_compat.txt").exists())
    else {
        eprintln!("SKIP sqlite corpus test: SQLite corpus checkout not found");
        return;
    };
    let mut compat_total = 0usize;
    let mut compat_legal = 0usize;
    let mut compat_invalid = 0usize;
    let mut compat_accepted = 0usize;
    let mut compat_invalid_rejected = 0usize;
    // Parse sqlite_oracle.json's statement sql/verdict pairs with the same
    // minimal JSON field reader used by the baseline corpus test.
    let oracle_text =
        std::fs::read_to_string(corpus_dir.join("sqlite_oracle.json")).unwrap();
    let mut oracle_verdicts = std::collections::HashMap::new();
    let mut current_sql: Option<String> = None;
    for raw_line in oracle_text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("\"sql\":") {
            current_sql = Some(parse_json_string_field(rest));
        } else if let Some(rest) = line.strip_prefix("\"verdict\":") {
            let verdict = parse_json_string_field(rest);
            if let Some(sql) = current_sql.take() {
                oracle_verdicts.insert(sql, verdict);
            }
        }
    }
    for raw in std::fs::read_to_string(corpus_dir.join("sqlite_compat.txt"))
        .unwrap()
        .lines()
    {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let sql = if let Some((sql, _)) = line.rsplit_once(" # ") {
            sql.trim()
        } else {
            line
        };
        compat_total += 1;
        let verdict = oracle_verdicts
            .get(sql)
            .map(|s| s.as_str())
            .unwrap_or("");
        let accepted = parse_sql_sqlite(sql).accepted;
        if verdict == "syntax-error" {
            compat_invalid += 1;
            if !accepted {
                compat_invalid_rejected += 1;
            }
        } else {
            compat_legal += 1;
            if accepted {
                compat_accepted += 1;
            }
        }
    }
    assert_eq!(compat_total, 2234);
    assert_eq!(compat_legal, 2230);
    assert_eq!(compat_invalid, 4);
    assert_eq!(compat_accepted, 2230);
    assert_eq!(compat_invalid_rejected, 4);

    let regress_text =
        std::fs::read_to_string(corpus_dir.join("sqlite_regress_sample.json")).unwrap();
    let mut regress_total = 0usize;
    let mut regress_legal_accepted = 0usize;
    let mut regress_invalid_rejected = 0usize;
    let mut regress_legal = 0usize;
    let mut regress_invalid = 0usize;
    let mut current_sql: Option<String> = None;
    for raw_line in regress_text.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("\"sql\":") {
            current_sql = Some(parse_json_string_field(rest));
        } else if let Some(rest) = line.strip_prefix("\"verdict\":") {
            let verdict = parse_json_string_field(rest);
            if let Some(sql) = current_sql.take() {
                regress_total += 1;
                let accepted = parse_sql_sqlite(&sql).accepted;
                if verdict == "syntax-error" {
                    regress_invalid += 1;
                    if !accepted {
                        regress_invalid_rejected += 1;
                    }
                } else {
                    regress_legal += 1;
                    if accepted {
                        regress_legal_accepted += 1;
                    }
                }
            }
        }
    }
    assert_eq!(regress_total, 2397);
    assert_eq!(regress_legal, 2394);
    assert_eq!(regress_invalid, 3);
    assert_eq!(regress_legal_accepted, 2394);
    assert_eq!(regress_invalid_rejected, 3);
}

fn parse_json_string_field(value: &str) -> String {
    let trimmed = value.trim().trim_end_matches(',').trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(trimmed);
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000c}'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Ok(cp) = u32::from_str_radix(&hex, 16) {
                    if let Some(ch) = char::from_u32(cp) {
                        out.push(ch);
                    }
                }
            }
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

#[test]
fn generated_rust_parser_sqlite_profile_accepts_sqlite_smoke_file() {
    let path = repo_root().join("tests/sqlite_superset_smoke.txt");
    let text = std::fs::read_to_string(&path).expect("read sqlite smoke file");
    let mut count = 0usize;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        count += 1;
        let outcome = parse_sql_sqlite(line);
        assert!(
            outcome.accepted,
            "sqlite profile rejected sqlite smoke line {:?}: {:?}",
            line, outcome
        );
    }
    assert!(count >= 40);
}

#[test]
fn parse_tree_api_exposes_tokens_and_rule_structure_for_both_profiles() {
    let spec = dendro_peg_rust_parser::grammar_spec();
    let tree = dendro_peg_rust_parser::parse_sql_tree(
        "SELECT a + 1 FROM t",
        dendro_peg_rust_parser::DialectProfile::DuckDb,
    )
    .expect("duckdb parse tree");
    assert_eq!(tree.tokens[0].text, "SELECT");
    assert_eq!(
        spec.rule_names
            .get(tree.nodes[tree.root].rule_id as usize)
            .copied(),
        Some("Program")
    );
    assert!(tree.nodes.len() > 1);
    assert!(tree.tokens.iter().any(|t| t.text == "a"));
    assert_eq!(tree.tokens.last().map(|t| t.text.as_str()), Some(""));

    let sqlite_tree = dendro_peg_rust_parser::parse_sql_tree(
        "SELECT [col one] FROM [t]",
        dendro_peg_rust_parser::DialectProfile::Sqlite,
    )
    .expect("sqlite profile parse tree");
    assert_eq!(sqlite_tree.tokens[0].text, "SELECT");
    assert!(sqlite_tree.tokens.iter().any(|t| t.text.contains("col one")));
}

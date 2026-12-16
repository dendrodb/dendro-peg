//! Integration tests that compile and run the generated Rust parser (included
//! by the `dendro-peg-rust-parser` crate) on sample SQL, feature smoke queries,
//! the SQLite corpus when available, and error-position cases.

use dendro_peg_rust_parser::{parse_sql, parse_sql_bytes};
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

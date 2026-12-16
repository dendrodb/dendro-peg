use dendro_peg_codegen::{generate, BackendKind};
use dendro_peg_grammar::load_vendor_with_overlay_dirs;
use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn gxx_available() -> bool {
    Command::new("g++")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn generated_cpp_compiles_and_parses_expected_cases() {
    if !gxx_available() {
        eprintln!("SKIP cpp runtime test: g++ not found");
        return;
    }
    let root = repo_root();
    let loaded = load_vendor_with_overlay_dirs(
        &root.join("grammar/duckdb-v2.0.1"),
        &[root.join("grammar/cli-shell")],
    )
    .unwrap();
    let tmp = std::env::temp_dir().join(format!(
        "dendro-peg-cpp-runtime-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    generate(BackendKind::Cpp, &loaded, &tmp).unwrap();

    let exe = tmp.join("peg-cli");
    let status = Command::new("g++")
        .args([
            "-std=c++17",
            "-O0",
            "-g0",
            "-I",
            root.join("runtime/include").to_str().unwrap(),
            "-I",
            tmp.to_str().unwrap(),
            root.join("runtime/src/tokenizer.cpp").to_str().unwrap(),
            root.join("runtime/src/normalize.cpp").to_str().unwrap(),
            root.join("runtime/src/matchers.cpp").to_str().unwrap(),
            root.join("runtime/src/engine.cpp").to_str().unwrap(),
            root.join("runtime/src/checks.cpp").to_str().unwrap(),
            tmp.join("duckdb_peg_parser.cpp").to_str().unwrap(),
            // peg_cli links both profiles; the SQLite parser is compiled from
            // the committed generated tree (relative include path).
            root.join("generated/duckdb-v2.0.1-sqlite/duckdb_peg_parser.cpp")
                .to_str()
                .unwrap(),
            root.join("cpp/peg_cli.cpp").to_str().unwrap(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .status()
        .expect("failed to spawn g++");
    assert!(status.success(), "g++ failed compiling generated parser");

    let cases: &[(&str, bool)] = &[
        ("SELECT 1", true),
        ("CREATE TABLE t (a INTEGER, b VARCHAR)", true),
        ("PIVOT tbl ON y IN ('a', 'b') USING sum(x)", true),
        ("SELECT a, sum(b) FROM t GROUP BY a QUALIFY row_number() OVER (PARTITION BY a ORDER BY b) = 1", true),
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
        ("INSERT OR IGNORE INTO u VALUES (1) ON CONFLICT(id) DO NOTHING", false),
        ("CREATE TABLE t (a REFERENCES p(id) ON DELETE CASCADE)", false),
        ("WITH t AS (SELECT 1), t AS (SELECT 2) SELECT * FROM t", false),
        ("SELECT ?0", false),
        ("SELECT FROM t", false),
        ("SELECT", false),
        ("SELECT sum(1) OVER nonexistent FROM t", false),
        ("SELECT sum(1) OVER w FROM t WINDOW w AS (), w AS ()", false),
        ("SELECT sum(1) OVER (PARTITION BY count(*) OVER()) FROM t", false),
        ("SELECT count(distinct) FROM t", false),
        ("INSERT INTO bad VALUES (1) ON CONFLICT(a) DO UPDATE SET excluded.b = 1", false),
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
        let output = Command::new(&exe)
            .arg("--query")
            .arg(query)
            .output()
            .expect("failed to run generated parser");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let accepted = stdout.trim() == "ACCEPT";
        assert_eq!(
            accepted, *expected,
            "unexpected result for {:?}: got {:?} (status {:?}) expected accepted={}",
            query, stdout, output.status, expected
        );
        assert_eq!(
            output.status.success(),
            *expected,
            "exit status mismatch for {:?}",
            query
        );
    }
    // SQLite superset profile through the same dual-profile CLI.
    let sqlite_cases: &[(&str, bool)] = &[
        // DuckDB-valid inputs still accepted.
        ("SELECT 1", true),
        ("SELECT a, sum(b) FROM t GROUP BY a QUALIFY row_number() OVER (PARTITION BY a ORDER BY b) = 1", true),
        ("SELECT list_transform([1,2,3], x -> x + 1)", true),
        ("CREATE TABLE t (a INT[], b STRUCT(x INT), c MAP(VARCHAR, INT))", true),
        // Parser-stage relaxations for SQLite-legal syntax.
        ("CREATE TABLE t(a)", true),
        ("CREATE TABLE t(a, b, PRIMARY KEY (a))", true),
        ("CREATE TABLE t (a REFERENCES p(id) ON DELETE CASCADE)", true),
        ("WITH t AS (SELECT 1), t AS (SELECT 2) SELECT * FROM t", true),
        ("SELECT ?0", true),
        ("INSERT OR IGNORE INTO u VALUES (1) ON CONFLICT(id) DO NOTHING", true),
        ("SELECT max(price) OVER (PARTITION BY count(*) OVER()) FROM products", true),
        ("SELECT sum(1) OVER nonexistent FROM t", true),
        ("SELECT count(distinct) OVER () FROM t", true),
        // Grammar/overlay families.
        ("CREATE TABLE t (id INTEGER, name TEXT) STRICT", true),
        ("CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, v INT) WITHOUT ROWID", true),
        ("CREATE TABLE t (a INT, b TEXT NOT NULL ON CONFLICT IGNORE) STRICT", true),
        ("CREATE TABLE t (a INT PRIMARY KEY DESC, b UNIQUE ON CONFLICT REPLACE)", true),
        ("CREATE TABLE t (a INT, PRIMARY KEY(a COLLATE NOCASE DESC), UNIQUE(a DESC))", true),
        ("CREATE TABLE t (a INT, FOREIGN KEY(a) REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED)", true),
        ("CREATE TABLE t (a INT, b TEXT COLLATE BINARY)", true),
        ("CREATE TABLE t (a ANY) STRICT", true),
        ("CREATE TABLE t (true INTEGER, false INTEGER, PRIMARY KEY (true, false))", true),
        ("CREATE TABLE true (id INTEGER, value TEXT)", true),
        ("INSERT INTO true (id, value) VALUES (1, true) RETURNING id, true", true),
        ("create table ''('' INTEGER) strict", true),
        ("CREATE TABLE t ( a INTEGER CONSTRAINT c PRIMARY KEY, b, d CONSTRAINT e )", true),
        ("CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES (1); END", true),
        ("CREATE TRIGGER tr BEFORE UPDATE OF a ON t BEGIN SELECT 1; END", true),
        ("PRAGMA foreign_keys = ON", true),
        ("SELECT id FROM t INDEXED BY t_idx WHERE id > 0", true),
        ("SELECT * FROM t NOT INDEXED", true),
        ("UPDATE OR IGNORE t SET a = 1", true),
        ("UPDATE OR REPLACE t SET a = 1", true),
        ("INSERT OR FAIL INTO t(a) VALUES (1) ON CONFLICT(a) DO UPDATE SET a = 2", true),
        ("INSERT INTO t VALUES (1) ON CONFLICT(a) DO UPDATE SET b = 1 ON CONFLICT(b) DO NOTHING", true),
        ("INSERT INTO t VALUES (1) ON CONFLICT(name COLLATE NOCASE) DO UPDATE SET b = 1", true),
        ("INSERT INTO t VALUES (1) ON CONFLICT(lower(name)) DO NOTHING", true),
        ("INSERT INTO t VALUES (1) ON CONFLICT(qt.a) DO NOTHING", true),
        ("INSERT INTO t VALUES (1) ON CONFLICT(a NULLS FIRST) DO NOTHING", true),
        ("SELECT * FROM a JOIN b WHERE a.id = b.id", true),
        ("SELECT * FROM (SELECT 1) JOIN (SELECT 2) x", true),
        ("SELECT null is (1 / 0), (1 / 0) is not null", true),
        ("CREATE INDEX temp.temp_items_value ON temp_items(value)", true),
        ("CREATE INDEX aux.i2 ON t2 ((main.t2.b + 1))", true),
        ("CREATE UNIQUE INDEX t_x ON t (x COLLATE BINARY)", true),
        ("SAVEPOINT inner", true),
        ("RELEASE inner", true),
        ("ROLLBACK TO inner", true),
        ("SELECT [col one] FROM [v_vb]", true),
        ("CREATE VIEW v_vb([col one]) AS SELECT a FROM t_vb", true),
        // All seven SQLite syntax-error rows must stay rejected.
        ("CREATE TABLE test8 (id INT PRIMARY KEY, name TEXT) STRICT INSERT INTO test8 VALUES(NULL, 'test')", false),
        ("CREATE TABLE t (a PRIMARY KEY INTEGER, b UNIQUE)", false),
        ("CREATE TYPE dbl BASE integer DECODE value * 2", false),
        ("INSERT INTO bad VALUES (1,'y') ON CONFLICT(a) DO UPDATE SET excluded.b = 'z'", false),
        ("CREATE TABLE test8 (id INT PRIMARY KEY, name TEXT) STRICT INSERT INTO test8 VALUES(NULL, 'test')", false),
        ("CREATE TABLE t (a PRIMARY KEY INTEGER, b UNIQUE)", false),
        ("CREATE TABLE t (a PRIMARY KEY INTEGER, b UNIQUE)", false),
        // DuckDB-specific checks that SQLite also rejects stay enforced.
        ("UPDATE t SET excluded.b = 1", false),
        ("SELECT 1; garbage", true),
        ("SELECT 1; SELECT", false),
        ("SELEC 1", false),
    ];
    for (query, expected) in sqlite_cases {
        let output = Command::new(&exe)
            .args(["--profile", "sqlite", "--query", query])
            .output()
            .expect("failed to run generated sqlite parser");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let accepted = stdout.trim() == "ACCEPT";
        assert_eq!(
            accepted, *expected,
            "unexpected sqlite result for {:?}: got {:?} (status {:?}) expected accepted={}",
            query, stdout, output.status, expected
        );
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

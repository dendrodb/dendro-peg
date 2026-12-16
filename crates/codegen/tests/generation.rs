use dendro_peg_codegen::{Backend, BackendKind, CodegenProfile};
use dendro_peg_codegen::cpp::CppBackend;
use dendro_peg_codegen::rust::RustBackend;
use dendro_peg_grammar::load_vendor_with_overlay_dirs;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn loaded() -> dendro_peg_grammar::LoadedGrammar {
    let root = repo_root();
    // DuckDB CLI-parity profile: SQLite overlays are profile-isolated and must
    // never be applied to the baseline grammar.
    load_vendor_with_overlay_dirs(
        &root.join("grammar/duckdb-v2.0.1"),
        &[root.join("grammar/cli-shell")],
    )
    .unwrap()
}

fn loaded_sqlite() -> dendro_peg_grammar::LoadedGrammar {
    let root = repo_root();
    load_vendor_with_overlay_dirs(
        &root.join("grammar/duckdb-v2.0.1"),
        &[root.join("grammar/cli-shell"), root.join("grammar/overlays")],
    )
    .unwrap()
}

#[test]
fn generated_cpp_is_identical_to_committed_artifacts() {
    let root = repo_root();
    let loaded = loaded();
    let generated = CppBackend.generate(&loaded).unwrap();

    let mut found = BTreeMap::new();
    for file in generated {
        let path = root.join("generated/duckdb-v2.0.1").join(&file.relative_path);
        let committed = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("missing committed generated file {}: {}", path.display(), e)
        });
        assert_eq!(
            committed, file.contents,
            "committed generated file {} is stale; run scripts/regen.sh",
            file.relative_path
        );
        found.insert(file.relative_path, file.contents);
    }
    assert!(found.contains_key("duckdb_peg_parser.cpp"));
    assert!(found.contains_key("duckdb_peg_parser.hpp"));
    assert!(found.contains_key("inlined_grammar.gram"));

    let cpp = &found["duckdb_peg_parser.cpp"];
    assert!(cpp.contains("static dendro_peg::Node* match_Program("));
    assert!(cpp.contains("static dendro_peg::Node* match_TopLevelStatement("));
    assert!(cpp.contains("ParseOutcome parse_sql(const std::string& sql)"));
    assert!(cpp.contains("ExpressionStatement"));
    assert!(cpp.contains("kLiterals[]"));
    // Generated code must be driven by the compiled grammar tables/functions,
    // not by reading .gram files at runtime.
    assert!(!cpp.contains("ifstream"));
    assert!(!cpp.contains(".gram"));
}

#[test]
fn cli_shell_overlay_adds_expression_statement_rule() {
    let root = repo_root();
    let pristine = load_vendor_with_overlay_dirs(&root.join("grammar/duckdb-v2.0.1"), &[]).unwrap();
    assert!(!pristine.grammar.contains("ExpressionStatement"));
    let with_shell = loaded();
    assert!(with_shell.grammar.contains("ExpressionStatement"));
    // Statement must be a choice with ExpressionStatement appended last.
    let stmt = with_shell.grammar.get("Statement").unwrap();
    match &stmt.expr {
        dendro_peg_grammar::Expr::Choice(children) => {
            let last = children.last().unwrap();
            assert_eq!(
                last,
                &dendro_peg_grammar::Expr::Reference("ExpressionStatement".into())
            );
        }
        other => panic!("unexpected Statement expression: {:?}", other),
    }
}

#[test]
fn pristine_combined_grammar_matches_upstream_size() {
    let root = repo_root();
    let pristine = load_vendor_with_overlay_dirs(&root.join("grammar/duckdb-v2.0.1"), &[]).unwrap();
    // Byte-identical to DuckDB v2.0.1 src/include/duckdb/parser/peg/inlined_grammar.gram.
    assert_eq!(pristine.combined_contents.len(), 78849);
    assert_eq!(pristine.combined_contents.lines().count(), 2461);
}

#[test]
fn generated_rust_is_identical_to_committed_artifacts() {
    let root = repo_root();
    let loaded = loaded();
    let generated = RustBackend.generate(&loaded).unwrap();

    let mut found = BTreeMap::new();
    for file in generated {
        let path = root
            .join("generated-rust/duckdb-v2.0.1")
            .join(&file.relative_path);
        let committed = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("missing committed generated Rust file {}: {}", path.display(), e)
        });
        assert_eq!(
            committed, file.contents,
            "committed generated Rust file {} is stale; run scripts/regen.sh",
            file.relative_path
        );
        found.insert(file.relative_path, file.contents);
    }
    assert!(found.contains_key("duckdb_peg_parser.rs"));
    assert!(found.contains_key("inlined_grammar.gram"));

    let rs = &found["duckdb_peg_parser.rs"];
    assert!(rs.contains("fn match_Program("));
    assert!(rs.contains("fn match_TopLevelStatement("));
    assert!(rs.contains("pub fn parse_sql("));
    assert!(rs.contains("pub fn parse_sql_bytes("));
    assert!(rs.contains("pub fn grammar_spec()"));
    assert!(rs.contains("ExpressionStatement"));
    assert!(rs.contains("K_LITERALS"));
    assert!(rs.contains("K_RULE_NAMES"));
    // Generated Rust code must be driven by the compiled grammar tables and
    // functions, not by reading .gram files at runtime.
    assert!(!rs.contains("std::fs"));
    assert!(!rs.contains("include_str!"));
    assert!(!rs.contains("read_to_string"));
    assert!(!rs.contains(".gram"));
    assert!(!rs.contains("unsafe"));
}

#[test]
fn rust_backend_writes_both_files_via_generate_api() {
    let root = repo_root();
    let loaded = loaded();
    let tmp = std::env::temp_dir().join(format!(
        "dendro-peg-rust-codegen-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    dendro_peg_codegen::generate(BackendKind::Rust, &loaded, &tmp).unwrap();
    let fresh_rs = std::fs::read_to_string(tmp.join("duckdb_peg_parser.rs")).unwrap();
    let committed_rs = std::fs::read_to_string(
        root.join("generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs"),
    )
    .unwrap();
    assert_eq!(fresh_rs, committed_rs);
    let fresh_gram = std::fs::read_to_string(tmp.join("inlined_grammar.gram")).unwrap();
    let committed_gram = std::fs::read_to_string(
        root.join("generated-rust/duckdb-v2.0.1/inlined_grammar.gram"),
    )
    .unwrap();
    assert_eq!(fresh_gram, committed_gram);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn generated_sqlite_cpp_is_identical_to_committed_artifacts() {
    let root = repo_root();
    let loaded = loaded_sqlite();
    let generated = CppBackend
        .generate_with_profile(&loaded, CodegenProfile::Sqlite)
        .unwrap();

    let mut found = BTreeMap::new();
    for file in generated {
        let path = root
            .join("generated/duckdb-v2.0.1-sqlite")
            .join(&file.relative_path);
        let committed = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("missing committed generated file {}: {}", path.display(), e)
        });
        assert_eq!(
            committed, file.contents,
            "committed generated file {} is stale; run scripts/regen.sh",
            file.relative_path
        );
        found.insert(file.relative_path, file.contents);
    }
    assert!(found.contains_key("duckdb_peg_parser.cpp"));
    assert!(found.contains_key("duckdb_peg_parser.hpp"));
    assert!(found.contains_key("inlined_grammar.gram"));

    let cpp = &found["duckdb_peg_parser.cpp"];
    let hpp = &found["duckdb_peg_parser.hpp"];
    assert!(hpp.contains("namespace dendro_peg_generated_sqlite {"));
    assert!(cpp.contains("namespace dendro_peg_generated_sqlite {"));
    assert!(cpp.contains("parse_with_profile"));
    assert!(cpp.contains("dendro_peg::DialectProfile::SQLITE"));
    assert!(cpp.contains("SqliteCreateTriggerStmt"));
    assert!(cpp.contains("SqliteTableOptions"));
    assert!(cpp.contains("SqliteOnConflictExpressionTarget"));
    assert!(cpp.contains("SqliteSavepointStatement"));
    // Generated code must be grammar-table driven, never runtime .gram IO.
    assert!(!cpp.contains("ifstream"));
    assert!(!cpp.contains(".gram"));
    // SQLite overlays must not leak into the DuckDB baseline generation.
    let duckdb_cpp =
        std::fs::read_to_string(root.join("generated/duckdb-v2.0.1/duckdb_peg_parser.cpp"))
            .unwrap();
    assert!(!duckdb_cpp.contains("SqliteCreateTriggerStmt"));
    assert!(!duckdb_cpp.contains("SqliteTableOptions"));
}

#[test]
fn generated_sqlite_rust_is_identical_to_committed_artifacts() {
    let root = repo_root();
    let loaded = loaded_sqlite();
    let generated = RustBackend
        .generate_with_profile(&loaded, CodegenProfile::Sqlite)
        .unwrap();

    let mut found = BTreeMap::new();
    for file in generated {
        let path = root
            .join("generated-rust/duckdb-v2.0.1-sqlite")
            .join(&file.relative_path);
        let committed = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("missing committed generated Rust file {}: {}", path.display(), e)
        });
        assert_eq!(
            committed, file.contents,
            "committed generated Rust file {} is stale; run scripts/regen.sh",
            file.relative_path
        );
        found.insert(file.relative_path, file.contents);
    }
    assert!(found.contains_key("duckdb_peg_parser.rs"));
    assert!(found.contains_key("inlined_grammar.gram"));

    let rs = &found["duckdb_peg_parser.rs"];
    assert!(rs.contains("pub fn parse_sql("));
    assert!(rs.contains("pub fn parse_sql_bytes("));
    assert!(rs.contains("parse_with_profile"));
    assert!(rs.contains("DialectProfile::Sqlite"));
    assert!(rs.contains("SqliteCreateTriggerStmt"));
    assert!(rs.contains("SqliteTableOptions"));
    assert!(rs.contains("SqliteOnConflictExpressionTarget"));
    assert!(!rs.contains("std::fs"));
    assert!(!rs.contains(".gram"));
    assert!(!rs.contains("unsafe"));
    let duckdb_rs = std::fs::read_to_string(
        root.join("generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs"),
    )
    .unwrap();
    assert!(!duckdb_rs.contains("SqliteCreateTriggerStmt"));
    assert!(!duckdb_rs.contains("DialectProfile"));
}

#[test]
fn sqlite_overlays_are_profile_isolated_and_keyword_driven() {
    let duckdb = loaded();
    let sqlite = loaded_sqlite();
    // Baseline grammar must not contain any SQLite overlay rule.
    assert!(!duckdb.grammar.contains("SqliteTableOptions"));
    assert!(!duckdb.grammar.contains("SqliteCreateTriggerStmt"));
    assert!(sqlite.grammar.contains("SqliteTableOptions"));
    assert!(sqlite.grammar.contains("SqliteCreateTriggerStmt"));
    assert!(sqlite.grammar.contains("SqliteSavepointStatement"));
    // Overlay keyword membership flows through the derived keyword maps/literal
    // table (no second keyword table).
    let base_true = duckdb.literal_table.lookup("true");
    let sqlite_true = sqlite.literal_table.lookup("true");
    assert!(!base_true.has_any_flags(dendro_peg_grammar::KEYWORD_COL_NAME));
    assert!(sqlite_true.has_any_flags(dendro_peg_grammar::KEYWORD_COL_NAME));
    let base_binary = duckdb.literal_table.lookup("binary");
    let sqlite_binary = sqlite.literal_table.lookup("binary");
    assert!(!base_binary.has_any_flags(dendro_peg_grammar::KEYWORD_COL_NAME));
    assert!(sqlite_binary.has_any_flags(dendro_peg_grammar::KEYWORD_COL_NAME));
    let base_any = duckdb.literal_table.lookup("any");
    let sqlite_any = sqlite.literal_table.lookup("any");
    assert!(!base_any.has_any_flags(dendro_peg_grammar::KEYWORD_TYPE_NAME));
    assert!(sqlite_any.has_any_flags(dendro_peg_grammar::KEYWORD_TYPE_NAME));
    // The combined inlined grammar records applied overlays at the tail.
    assert!(sqlite
        .combined_contents
        .contains("# overlay sqlite-0100-identifiers-keywords.overlay:"));
    assert!(!duckdb.combined_contents.contains("sqlite-0100"));
}

#[test]
fn backend_names_are_stable() {
    assert_eq!(CppBackend.name(), "cpp");
    assert_eq!(RustBackend.name(), "rust");
}

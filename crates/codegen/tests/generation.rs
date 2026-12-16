use dendro_peg_codegen::{Backend, BackendKind};
use dendro_peg_codegen::cpp::CppBackend;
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
fn rust_backend_is_explicitly_reserved() {
    let root = repo_root();
    let loaded = loaded();
    let err = dendro_peg_codegen::generate(BackendKind::Rust, &loaded, &root.join("target"))
        .unwrap_err();
    assert!(err.message.contains("rust backend is reserved"));
}

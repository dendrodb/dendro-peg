//! Generated Rust parser crate for the vendored DuckDB v2.0.1 PEG grammar.
//!
//! The actual parser modules are committed under `generated-rust/` and
//! reproduced byte-for-byte by `scripts/regen.sh`; they are compiled here so
//! `cargo build` / `cargo test` always exercise the generated code:
//!   - `duckdb-v2.0.1/`        DuckDB CLI-parity profile (default)
//!   - `duckdb-v2.0.1-sqlite/` SQLite superset profile

#![forbid(unsafe_code)]

#[allow(
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports
)]
mod generated {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs"
    ));
}

#[allow(
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unused_imports
)]
mod generated_sqlite {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../generated-rust/duckdb-v2.0.1-sqlite/duckdb_peg_parser.rs"
    ));
}

pub use generated::{
    grammar_spec, parse_sql, parse_sql_bytes, parse_sql_tree, parse_sql_tree_bytes,
};
pub use generated_sqlite::{
    grammar_spec as grammar_spec_sqlite, parse_sql as parse_sql_sqlite,
    parse_sql_bytes as parse_sql_bytes_sqlite, parse_sql_tree as parse_sql_tree_sqlite,
    parse_sql_tree_bytes as parse_sql_tree_bytes_sqlite,
};
pub use dendro_peg_runtime::{
    AtomKind, DialectProfile, GrammarSpec, Node, NodeId, NodeKind, ParseError, ParseOutcome,
    ParseTree, Token, TokenType,
};

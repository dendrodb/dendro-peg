//! Generated Rust parser crate for the vendored DuckDB v2.0.1 PEG grammar.
//!
//! The actual parser module (`generated-rust/duckdb-v2.0.1/duckdb_peg_parser.rs`)
//! is committed and reproduced byte-for-byte by `scripts/regen.sh`; it is
//! compiled here so `cargo build` / `cargo test` always exercise the generated
//! code, not just text assertions.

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

pub use generated::{grammar_spec, parse_sql, parse_sql_bytes};
pub use dendro_peg_runtime::{ParseError, ParseOutcome};

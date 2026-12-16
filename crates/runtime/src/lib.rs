//! dendro-peg Rust runtime (tokenizer + PEG recognizer + parser-stage checks).
//!
//! Port of the C++ runtime (`runtime/src/*.cpp`), which itself ports DuckDB
//! v2.0.1 PEG parser semantics (src/parser/peg/*, src/parser/parser.cpp).
//! DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.
//!
//! Pure `std`, no `unsafe`, no runtime grammar file IO: generated parsers embed
//! the compiled literal/rule tables.

#![forbid(unsafe_code)]

pub mod checks;
pub mod engine;
pub mod matchers;
pub mod normalize;
pub mod tokenizer;
pub mod types;

pub use checks::{validate_semantics, validate_semantics_with_profile};
pub use engine::{
    collect_rule_nodes, find_first_rule, find_rule_id, node_first_token, node_text_span, parse,
    parse_bytes, parse_bytes_with_profile, parse_tree_bytes, parse_tree_bytes_with_profile, parse_with_profile,
};
pub use matchers::MatchState;
pub use normalize::{normalize_sql, normalize_sql_bytes, validate_utf8};
pub use tokenizer::{lookup_literal, tokenize_sql, tokenize_sql_with_profile};
pub use types::{
    profile_config, AtomKind, DialectProfile, GrammarSpec, LiteralEntry, LiteralInfo, MemoResult,
    Node, NodeId, NodeKind, ParseError, ParseOutcome, ParseTree, ProfileConfig, SuggestionState,
    Token, TokenType, KEYWORD_BARE_LABEL, KEYWORD_COL_NAME, KEYWORD_RESERVED, KEYWORD_TYPE_FUNC,
    KEYWORD_TYPE_NAME, KEYWORD_UNRESERVED, PROFILE_CONFIGS,
};

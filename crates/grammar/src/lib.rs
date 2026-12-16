//! dendro-peg grammar compiler: DuckDB PEG grammar parser, validator,
//! keyword/literal tables, overlay mechanism, and macro expansion.

pub mod expand;
pub mod grammar;
pub mod keyword;
pub mod loader;
pub mod overlay;

pub use expand::{expand_rule, expand_expr, expr_references, reachable_rules};
pub use grammar::{
    parse_peg_rules, parse_single_rule, Expr, Grammar, GrammarError, Rule,
};
pub use keyword::{
    identifier_mask, KeywordMaps, LiteralEntry, LiteralInfo, LiteralTable, SuggestionState,
    KEYWORD_BARE_LABEL, KEYWORD_COL_NAME, KEYWORD_RESERVED, KEYWORD_TYPE_FUNC,
    KEYWORD_TYPE_NAME, KEYWORD_UNRESERVED,
};
pub use loader::{
    check_undefined_rules, check_unused_rules, load_vendor, load_vendor_with_overlay_dirs, load_vendor_with_overlays,
    rule_references, LoadedGrammar,
};
pub use overlay::{apply_overlay, load_overlays, Directive, OverlayPatch};

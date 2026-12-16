//! Shared runtime types: errors, tokens, literal table, grammar spec, parse
//! tree nodes and matcher state structures.  Mirrors
//! `runtime/include/dendro_peg/runtime.hpp`.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub offset: usize,
    pub syntax_error: bool,
}

impl ParseError {
    pub fn new(message: impl Into<String>, offset: usize, syntax_error: bool) -> Self {
        Self {
            message: message.into(),
            offset,
            syntax_error,
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseOutcome {
    pub accepted: bool,
    pub syntax_error: bool,
    pub message: String,
    /// Byte offset of the error when one is known (normalize/tokenizer/matcher
    /// errors and the rejection token offset for generic syntax errors).
    pub offset: Option<usize>,
}

impl ParseOutcome {
    pub fn accepted() -> Self {
        Self {
            accepted: true,
            syntax_error: false,
            message: String::new(),
            offset: None,
        }
    }

    pub fn rejected(message: impl Into<String>, syntax_error: bool, offset: Option<usize>) -> Self {
        Self {
            accepted: false,
            syntax_error,
            message: message.into(),
            offset,
        }
    }
}

/// Compile-time dialect profile for a generated parser.
///
/// The profile gates only explicit, documented runtime behavior: lexical
/// extensions (e.g. SQLite bracket-quoted identifiers) and parser-stage
/// semantic checks.  Grammar syntax itself still comes entirely from the
/// generated PEG tables/overlay pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DialectProfile {
    DuckDb = 0,
    Sqlite = 1,
}

impl DialectProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            DialectProfile::DuckDb => "duckdb",
            DialectProfile::Sqlite => "sqlite",
        }
    }

    pub fn parse_name(name: &str) -> Option<Self> {
        match name {
            "duckdb" => Some(DialectProfile::DuckDb),
            "sqlite" => Some(DialectProfile::Sqlite),
            _ => None,
        }
    }
}

/// Explicit profile-gated lexer / parser-stage configuration table.  Keeping
/// the switches in one const table makes profile differences auditable and
/// generated code selects a row by passing its `DialectProfile` to the runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileConfig {
    pub profile: DialectProfile,
    pub name: &'static str,
    /// SQLite bracket-quoted identifiers (`[name]`) in the tokenizer and
    /// identifier matchers.
    pub bracket_identifiers: bool,
    /// Relax DuckDB PEGTransformer parser-stage semantic checks that SQLite's
    /// parser accepts as syntax.
    pub sqlite_semantic_policy: bool,
}

pub const PROFILE_CONFIGS: [ProfileConfig; 2] = [
    ProfileConfig {
        profile: DialectProfile::DuckDb,
        name: "duckdb",
        bracket_identifiers: false,
        sqlite_semantic_policy: false,
    },
    ProfileConfig {
        profile: DialectProfile::Sqlite,
        name: "sqlite",
        bracket_identifiers: true,
        sqlite_semantic_policy: true,
    },
];

pub fn profile_config(profile: DialectProfile) -> ProfileConfig {
    PROFILE_CONFIGS[profile as usize]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TokenType {
    Invalid = 0,
    Keyword,
    StringLiteral,
    NumberLiteral,
    Operator,
    Identifier,
    Comment,
    Terminator,
    EndOfInput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SuggestionState {
    Variable,
    CatalogName,
    SchemaName,
    TableName,
    TypeName,
    ColumnName,
    FileName,
    ScalarFunctionName,
    TableFunctionName,
    PragmaName,
    SettingName,
    BareLabel,
}

// Keyword category flag bits (must match crates/grammar/src/keyword.rs and
// runtime/include/dendro_peg/runtime.hpp).
pub const KEYWORD_UNRESERVED: u8 = 1 << 0;
pub const KEYWORD_RESERVED: u8 = 1 << 1;
pub const KEYWORD_TYPE_FUNC: u8 = 1 << 2;
pub const KEYWORD_COL_NAME: u8 = 1 << 3;
pub const KEYWORD_TYPE_NAME: u8 = 1 << 4;
pub const KEYWORD_BARE_LABEL: u8 = 1 << 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiteralInfo {
    pub id: u16,
    pub flags: u8,
}

impl LiteralInfo {
    pub fn is_keyword(&self) -> bool {
        self.flags != 0
    }

    pub fn has_any_flags(&self, mask: u8) -> bool {
        (self.flags & mask) != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub token_type: TokenType,
    pub text: String,
    pub offset: usize,
    pub length: usize,
    pub unterminated: bool,
    pub preceded_by_newline: bool,
    pub preceded_by_block_comment: bool,
    pub literal: LiteralInfo,
}

impl Default for Token {
    fn default() -> Self {
        Self {
            token_type: TokenType::Invalid,
            text: String::new(),
            offset: 0,
            length: 0,
            unterminated: false,
            preceded_by_newline: false,
            preceded_by_block_comment: false,
            literal: LiteralInfo::default(),
        }
    }
}

/// Literal entry in the generated table, sorted by canonical ASCII-lowercase
/// text.
#[derive(Clone, Copy, Debug)]
pub struct LiteralEntry {
    pub text: &'static str,
    pub id: u16,
    pub flags: u8,
}

pub struct GrammarSpec {
    pub literals: &'static [LiteralEntry],
    pub max_literal_length: usize,
    pub rule_names: &'static [&'static str],
}

impl fmt::Debug for GrammarSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrammarSpec")
            .field("literals", &self.literals.len())
            .field("max_literal_length", &self.max_literal_length)
            .field("rule_names", &self.rule_names.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeKind {
    Rule = 0,
    Literal,
    Sequence,
    Choice,
    Optional,
    Repeat,
    OptionalRepeat,
    Atom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum AtomKind {
    Literal = 1,
    Identifier,
    ReservedIdentifier,
    NumberLiteral,
    StringLiteral,
    DottedName,
    Operator,
    EndOfInput,
}

pub type NodeId = usize;

/// Full parse tree product of a successful parse: normalized SQL text, the
/// token stream (comments excluded; offsets refer to `normalized_sql`) and the
/// PEG node pool rooted at `root`.  Existing `ParseOutcome` callers ignore it;
/// bridge consumers use this to lower DuckDB syntax without re-implementing a
/// parser or replaying raw SQL strings.
#[derive(Clone, Debug)]
pub struct ParseTree {
    pub normalized_sql: String,
    pub tokens: Vec<Token>,
    pub nodes: Vec<Node>,
    pub root: NodeId,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub rule_id: u32,
    /// rule: unused; choice: alternative index; literal: literal id; atom:
    /// `AtomKind as u32`.
    pub aux: u32,
    pub begin_tok: usize,
    pub end_tok: usize,
    pub children: Vec<NodeId>,
}

impl Node {
    pub fn new(
        kind: NodeKind,
        rule_id: u32,
        aux: u32,
        begin_tok: usize,
        end_tok: usize,
        children: Vec<NodeId>,
    ) -> Self {
        Self {
            kind,
            rule_id,
            aux,
            begin_tok,
            end_tok,
            children,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MemoResult {
    pub node: Option<NodeId>,
    pub end_pos: usize,
}

pub type RootMatcher =
    fn(&mut crate::matchers::MatchState<'_>) -> Result<Option<NodeId>, ParseError>;

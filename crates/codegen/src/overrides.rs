//! Terminal rule overrides ported from DuckDB v2.0.1's
//! `ParsedGrammar::BuildTerminalRuleOverrides` (`compiled_grammar.cpp`) and
//! `MatcherFactory` suggestion states.

use dendro_peg_grammar::SuggestionState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalOverride {
    Identifier(SuggestionState),
    ReservedIdentifier(SuggestionState),
    NumberLiteral,
    DottedName,
    StringLiteral,
    OperatorLiteral,
    AnyOperatorLiteral,
    EndOfInput,
}

pub const TERMINAL_OVERRIDES: &[(&str, TerminalOverride)] = &[
    ("Identifier", TerminalOverride::Identifier(SuggestionState::Variable)),
    ("ReservedIdentifier", TerminalOverride::ReservedIdentifier(SuggestionState::Variable)),
    ("BareColLabel", TerminalOverride::Identifier(SuggestionState::BareLabel)),
    ("CatalogName", TerminalOverride::Identifier(SuggestionState::CatalogName)),
    ("SchemaName", TerminalOverride::Identifier(SuggestionState::SchemaName)),
    ("ReservedSchemaName", TerminalOverride::ReservedIdentifier(SuggestionState::SchemaName)),
    ("TableName", TerminalOverride::Identifier(SuggestionState::TableName)),
    ("ReservedTableName", TerminalOverride::ReservedIdentifier(SuggestionState::TableName)),
    ("ColumnName", TerminalOverride::Identifier(SuggestionState::ColumnName)),
    ("ReservedColumnName", TerminalOverride::ReservedIdentifier(SuggestionState::ColumnName)),
    ("IndexName", TerminalOverride::Identifier(SuggestionState::Variable)),
    ("ReservedIndexName", TerminalOverride::ReservedIdentifier(SuggestionState::Variable)),
    ("SequenceName", TerminalOverride::Identifier(SuggestionState::Variable)),
    (
        "FunctionName",
        TerminalOverride::Identifier(SuggestionState::ScalarFunctionName),
    ),
    (
        "ReservedFunctionName",
        TerminalOverride::ReservedIdentifier(SuggestionState::ScalarFunctionName),
    ),
    ("ReservedKeyword", TerminalOverride::ReservedIdentifier(SuggestionState::Variable)),
    (
        "TableFunctionName",
        TerminalOverride::Identifier(SuggestionState::TableFunctionName),
    ),
    (
        "ReservedTableFunctionName",
        TerminalOverride::ReservedIdentifier(SuggestionState::TableFunctionName),
    ),
    ("TypeName", TerminalOverride::Identifier(SuggestionState::TypeName)),
    ("ReservedTypeName", TerminalOverride::ReservedIdentifier(SuggestionState::TypeName)),
    ("PragmaName", TerminalOverride::Identifier(SuggestionState::PragmaName)),
    ("SettingName", TerminalOverride::Identifier(SuggestionState::SettingName)),
    (
        "CopyOptionName",
        TerminalOverride::ReservedIdentifier(SuggestionState::Variable),
    ),
    ("NumberLiteral", TerminalOverride::NumberLiteral),
    ("DottedName", TerminalOverride::DottedName),
    ("StringLiteral", TerminalOverride::StringLiteral),
    ("OperatorLiteral", TerminalOverride::OperatorLiteral),
    ("AnyOperatorLiteral", TerminalOverride::AnyOperatorLiteral),
    ("EndOfInput", TerminalOverride::EndOfInput),
];

pub fn find_override(name: &str) -> Option<TerminalOverride> {
    TERMINAL_OVERRIDES
        .iter()
        .find(|(rule, _)| *rule == name)
        .map(|(_, kind)| *kind)
}

pub fn is_terminal_override(name: &str) -> bool {
    find_override(name).is_some()
}

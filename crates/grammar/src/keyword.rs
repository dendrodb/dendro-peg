//! Keyword category maps and literal table.
//!
//! This mirrors DuckDB v2.0.1's `ParsedGrammarKeywordHelper` /
//! `GrammarLiteralTable` / `DefaultKeywordMaps` semantics:
//! keyword maps are derived from the grammar keyword rules (so grammar overlays
//! can change keyword membership), and every grammar literal and keyword is
//! registered in a case-insensitive literal table that also carries the keyword
//! category flags used by identifier matchers and the tokenizer.

use crate::grammar::{Expr, Grammar, GrammarError};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const KEYWORD_UNRESERVED: u8 = 1 << 0;
pub const KEYWORD_RESERVED: u8 = 1 << 1;
pub const KEYWORD_TYPE_FUNC: u8 = 1 << 2;
pub const KEYWORD_COL_NAME: u8 = 1 << 3;
pub const KEYWORD_TYPE_NAME: u8 = 1 << 4;
pub const KEYWORD_BARE_LABEL: u8 = 1 << 5;

/// Mirrors DuckDB's `SuggestionState` only as far as identifier masks care.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// Port of `DefaultKeywordMaps::GetIdentifierMask`.
pub fn identifier_mask(state: SuggestionState) -> u8 {
    match state {
        SuggestionState::BareLabel => KEYWORD_BARE_LABEL,
        SuggestionState::TypeName => KEYWORD_UNRESERVED | KEYWORD_TYPE_NAME,
        SuggestionState::ScalarFunctionName | SuggestionState::TableFunctionName => {
            KEYWORD_UNRESERVED | KEYWORD_TYPE_FUNC
        }
        _ => KEYWORD_UNRESERVED | KEYWORD_COL_NAME,
    }
}

#[derive(Clone, Debug, Default)]
pub struct KeywordMaps {
    pub reserved: BTreeSet<String>,
    pub unreserved: BTreeSet<String>,
    pub colname: BTreeSet<String>,
    pub typefunc: BTreeSet<String>,
    pub typename: BTreeSet<String>,
    pub bare_label: BTreeSet<String>,
}

impl KeywordMaps {
    pub fn from_grammar(grammar: &Grammar) -> Result<Self, GrammarError> {
        let mut maps = KeywordMaps::default();
        let mapping: [(&str, bool, &str); 6] = [
            ("ReservedKeyword", false, "reserved"),
            ("UnreservedKeyword", false, "unreserved"),
            ("ColumnNameKeyword", false, "colname"),
            ("TypeFuncKeyword", false, "typefunc"),
            ("TypeNameKeyword", false, "typename"),
            ("BareLabelKeyword", true, "bare_label"),
        ];
        for (rule_name, optional, target) in mapping {
            if optional && !grammar.contains(rule_name) {
                continue;
            }
            let mut active = BTreeSet::new();
            let mut keywords = BTreeSet::new();
            populate_keyword_map(grammar, rule_name, rule_name, &mut keywords, &mut active)?;
            match target {
                "reserved" => maps.reserved = keywords,
                "unreserved" => maps.unreserved = keywords,
                "colname" => maps.colname = keywords,
                "typefunc" => maps.typefunc = keywords,
                "typename" => maps.typename = keywords,
                "bare_label" => maps.bare_label = keywords,
                _ => unreachable!(),
            }
        }
        for keyword in &maps.bare_label {
            if !maps.unreserved.contains(keyword) && !maps.colname.contains(keyword) {
                return Err(GrammarError::new(format!(
                    "Bare label keyword '{}' is not an unreserved or column-name keyword",
                    keyword
                )));
            }
        }
        Ok(maps)
    }

    pub fn lookup_flags(&self, text_lower: &str) -> u8 {
        let mut flags = 0;
        if self.unreserved.contains(text_lower) {
            flags |= KEYWORD_UNRESERVED;
        }
        if self.reserved.contains(text_lower) {
            flags |= KEYWORD_RESERVED;
        }
        if self.typefunc.contains(text_lower) {
            flags |= KEYWORD_TYPE_FUNC;
        }
        if self.colname.contains(text_lower) {
            flags |= KEYWORD_COL_NAME;
        }
        if self.typename.contains(text_lower) {
            flags |= KEYWORD_TYPE_NAME;
        }
        if self.bare_label.contains(text_lower) {
            flags |= KEYWORD_BARE_LABEL;
        }
        flags
    }

    /// Port of `DefaultKeywordMaps::ToLiteralMap`: the five primary categories
    /// (bare-label is orthogonal and every entry is already in unreserved or
    /// colname) with all category flags merged.
    pub fn to_literal_map(&self) -> BTreeMap<String, u8> {
        let mut result = BTreeMap::new();
        for set in [
            &self.reserved,
            &self.unreserved,
            &self.colname,
            &self.typefunc,
            &self.typename,
        ] {
            for word in set {
                result.insert(word.clone(), self.lookup_flags(word));
            }
        }
        result
    }
}

fn populate_keyword_map(
    grammar: &Grammar,
    root_rule_name: &str,
    rule_name: &str,
    keyword_map: &mut BTreeSet<String>,
    active_rules: &mut BTreeSet<String>,
) -> Result<(), GrammarError> {
    if !active_rules.insert(rule_name.to_string()) {
        return Err(GrammarError::new(format!(
            "Keyword grammar rule '{}' contains a recursive reference to rule '{}'",
            root_rule_name, rule_name
        )));
    }
    let rule = grammar.get(rule_name).ok_or_else(|| {
        GrammarError::new(format!(
            "No registered data exists for keyword rule '{}'",
            rule_name
        ))
    })?;
    if !rule.parameters.is_empty() {
        return Err(GrammarError::new(format!(
            "Keyword grammar rule '{}' references parameterized rule '{}'",
            root_rule_name, rule_name
        )));
    }
    expression_to_keyword(
        grammar,
        root_rule_name,
        rule_name,
        &rule.expr,
        keyword_map,
        active_rules,
    )?;
    active_rules.remove(rule_name);
    Ok(())
}

fn expression_to_keyword(
    grammar: &Grammar,
    root_rule_name: &str,
    rule_name: &str,
    expression: &Expr,
    keyword_map: &mut BTreeSet<String>,
    active_rules: &mut BTreeSet<String>,
) -> Result<(), GrammarError> {
    match expression {
        Expr::Literal(text) => {
            keyword_map.insert(text.to_ascii_lowercase());
            Ok(())
        }
        Expr::Reference(name) => {
            populate_keyword_map(grammar, root_rule_name, name, keyword_map, active_rules)
        }
        Expr::Choice(children) => {
            for child in children {
                expression_to_keyword(
                    grammar,
                    root_rule_name,
                    rule_name,
                    child,
                    keyword_map,
                    active_rules,
                )?;
            }
            Ok(())
        }
        other => {
            let token = match other {
                Expr::Sequence(_) => "SEQUENCE",
                Expr::Optional(_) => "OPTIONAL",
                Expr::Repeat(_) => "REPEAT",
                Expr::OptionalRepeat(_) => "OPTIONAL_REPEAT",
                Expr::FunctionCall { .. } => "FUNCTION_CALL",
                Expr::Regex(_) => "REGEX",
                _ => "UNKNOWN",
            };
            Err(GrammarError::new(format!(
                "Keyword grammar rule '{}' contains unsupported token '{}' in rule '{}'",
                root_rule_name, token, rule_name
            )))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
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

#[derive(Clone, Debug)]
pub struct LiteralEntry {
    /// Canonicalized (ASCII-lowercased) literal text.
    pub text: String,
    pub info: LiteralInfo,
}

#[derive(Clone, Debug, Default)]
pub struct LiteralTable {
    /// Entries sorted by canonical lowercase text for binary search.
    pub entries: Vec<LiteralEntry>,
    pub max_literal_length: usize,
}

impl LiteralTable {
    /// Builds the table with exact upstream registration order:
    /// 1. every LITERAL expression in every grammar rule (including overridden
    ///    rule bodies, just like `GrammarLiteralTable`),
    /// 2. keyword map entries with category flags (adding flags to existing
    ///    entries or creating new ones).
    pub fn build(grammar: &Grammar, keyword_maps: &KeywordMaps) -> Result<Self, GrammarError> {
        let mut by_text: HashMap<String, LiteralInfo> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut next_id: usize = 1;
        let mut max_literal_length = 0usize;

        let mut register = |text: &str, flags: u8| -> Result<(), GrammarError> {
            let key = text.to_ascii_lowercase();
            max_literal_length = max_literal_length.max(text.len());
            if let Some(info) = by_text.get_mut(&key) {
                info.flags |= flags;
            } else {
                if next_id > u16::MAX as usize {
                    return Err(GrammarError::new("Grammar has too many distinct literals"));
                }
                let info = LiteralInfo {
                    id: next_id as u16,
                    flags,
                };
                next_id += 1;
                order.push(key.clone());
                by_text.insert(key, info);
            }
            Ok(())
        };

        // GrammarLiteralTable iterates all rules' expressions.  Order only
        // affects IDs; our deterministic rule order is fine for equality.
        let mut literals = Vec::new();
        for rule in &grammar.rules {
            rule.expr.collect_literals(&mut literals);
        }
        for text in &literals {
            register(text, 0)?;
        }
        for (word, flags) in keyword_maps.to_literal_map() {
            register(&word, flags)?;
        }

        let mut entries: Vec<LiteralEntry> = order
            .into_iter()
            .map(|key| {
                let info = by_text[&key];
                LiteralEntry { text: key, info }
            })
            .collect();
        entries.sort_by(|a, b| a.text.as_bytes().cmp(b.text.as_bytes()));
        Ok(Self {
            entries,
            max_literal_length,
        })
    }

    pub fn lookup(&self, text: &str) -> LiteralInfo {
        if text.len() > self.max_literal_length {
            return LiteralInfo::default();
        }
        let key = text.to_ascii_lowercase();
        match self
            .entries
            .binary_search_by(|entry| entry.text.as_bytes().cmp(key.as_bytes()))
        {
            Ok(idx) => self.entries[idx].info,
            Err(_) => LiteralInfo::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::load_vendor;
    use std::path::PathBuf;

    fn vendor_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../grammar/duckdb-v2.0.1")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn keyword_flags_match_duckdb_categories() {
        let loaded = load_vendor(&vendor_dir()).unwrap();
        let select = loaded.literal_table.lookup("SELECT");
        assert!(select.is_keyword());
        assert!(select.has_any_flags(KEYWORD_RESERVED));
        assert!(!select.has_any_flags(KEYWORD_UNRESERVED));
        // ASOF appears in func_name_keyword and type_name_keyword lists: both
        // TYPE_FUNC (union via TypeFuncKeyword) and TYPE_NAME flags.
        let asof = loaded.literal_table.lookup("asof");
        assert!(asof.has_any_flags(KEYWORD_TYPE_FUNC));
        assert!(asof.has_any_flags(KEYWORD_TYPE_NAME));
        // TypeNameKeyword only type_name list, FuncNameKeyword only func
        // list, and TypeFuncKeyword is their union: a func-only keyword has
        // TYPE_FUNC but not TYPE_NAME.
        let func_only: Vec<_> = loaded
            .keyword_maps
            .typefunc
            .difference(&loaded.keyword_maps.typename)
            .take(1)
            .cloned()
            .collect();
        assert_eq!(func_only.len(), 1);
        let info = loaded.literal_table.lookup(&func_only[0]);
        assert!(info.has_any_flags(KEYWORD_TYPE_FUNC));
        assert!(!info.has_any_flags(KEYWORD_TYPE_NAME));
    }

    #[test]
    fn identifier_masks() {
        assert_eq!(
            identifier_mask(SuggestionState::BareLabel),
            KEYWORD_BARE_LABEL
        );
        assert_eq!(
            identifier_mask(SuggestionState::TypeName),
            KEYWORD_UNRESERVED | KEYWORD_TYPE_NAME
        );
        assert_eq!(
            identifier_mask(SuggestionState::TableName),
            KEYWORD_UNRESERVED | KEYWORD_COL_NAME
        );
        assert_eq!(
            identifier_mask(SuggestionState::ScalarFunctionName),
            KEYWORD_UNRESERVED | KEYWORD_TYPE_FUNC
        );
    }
}

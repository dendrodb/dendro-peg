//! Atomic matchers and parse-tree construction ported from DuckDB v2.0.1:
//!   matcher/identifier_matcher.hpp, number_literal_matcher.hpp,
//!   string_literal_matcher.hpp, operator_matcher.hpp, dotted_name_matcher.hpp,
//!   end_of_input_matcher.hpp, special_string_utils.hpp
//! DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

use crate::types::{
    profile_config, AtomKind, DialectProfile, GrammarSpec, MemoResult, Node, NodeId, NodeKind,
    ParseError, SuggestionState, Token, TokenType, KEYWORD_BARE_LABEL, KEYWORD_COL_NAME,
    KEYWORD_TYPE_FUNC, KEYWORD_TYPE_NAME, KEYWORD_UNRESERVED,
};
use std::collections::HashMap;

#[inline]
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

#[inline]
fn is_alpha(c: u8) -> bool {
    c.is_ascii_alphabetic()
}

#[inline]
fn string_util_is_operator(c: u8) -> bool {
    if c == b'_' {
        return false;
    }
    (b'!'..=b'/').contains(&c)
        || (b':'..=b'@').contains(&c)
        || (b'['..=b'`').contains(&c)
        || (b'{'..=b'~').contains(&c)
}

fn is_single_byte_operator(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'{' | b'}' | b'[' | b']' | b',' | b':' | b'?' | b'$' | b'#'
    )
}

#[inline]
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn character_is_initial_number(c: u8) -> bool {
    is_digit(c) || c == b'.'
}

fn character_is_scientific(c: u8) -> bool {
    c == b'e' || c == b'E'
}

fn character_is_number(c: u8) -> bool {
    if character_is_initial_number(c) {
        return true;
    }
    matches!(c, b'e' | b'E' | b'_')
}

fn character_is_control_flow(c: u8) -> bool {
    matches!(c, b'\'' | b';' | b'"' | b'.')
}

// Tokenizer::CharacterIsKeyword
fn character_is_keyword(c: u8) -> bool {
    if is_single_byte_operator(c) {
        return false;
    }
    if string_util_is_operator(c) {
        return false;
    }
    if is_space(c) {
        return false;
    }
    if character_is_control_flow(c) {
        return false;
    }
    true
}

// Tokenizer::CharacterIsOperator (narrow operator alphabet)
fn character_is_operator(c: u8) -> bool {
    matches!(
        c,
        b'+' | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'^'
            | b'<'
            | b'>'
            | b'='
            | b'~'
            | b'!'
            | b'@'
            | b'&'
            | b'|'
    )
}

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

fn supports_string_literal(state: SuggestionState) -> bool {
    matches!(state, SuggestionState::TableName | SuggestionState::FileName)
}

fn is_quote_delimiter(c: u8) -> bool {
    c == b'"' || c == b'`'
}

fn is_quoted(text: &[u8]) -> bool {
    if text.len() < 2 {
        return false;
    }
    let front = text[0];
    is_quote_delimiter(front) && front == *text.last().unwrap()
}

fn is_single_quoted(text: &[u8]) -> bool {
    !text.is_empty() && text[0] == b'\'' && *text.last().unwrap() == b'\''
}

fn is_bracket_quoted(text: &[u8]) -> bool {
    text.len() >= 2 && text[0] == b'[' && *text.last().unwrap() == b']'
}

fn is_identifier(text: &[u8], state: SuggestionState, profile: DialectProfile) -> bool {
    if text.is_empty() {
        return false;
    }
    if is_single_quoted(text) && supports_string_literal(state) {
        return true;
    }
    if is_quoted(text) {
        return true;
    }
    if profile_config(profile).bracket_identifiers && is_bracket_quoted(text) {
        return true;
    }
    if character_is_initial_number(text[0]) {
        return false;
    }
    if *text.last().unwrap() == b'\'' {
        return false;
    }
    character_is_keyword(text[0])
}

fn has_special_precedence(op: &[u8]) -> bool {
    match op.len() {
        1 => matches!(op[0], b'=' | b'<' | b'>' | b'~'),
        2 => matches!(
            op,
            b"->" | b"<=" | b">=" | b"!=" | b"==" | b"<>" | b"~~" | b"~*" | b"!~"
        ),
        3 => matches!(op, b"~~*" | b"~~~" | b"!~~" | b"!~*"),
        4 => op == b"!~~*",
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpecialStringCharacter {
    Standard,
    NationalString,
    HexadecimalString,
    EscapeString,
    BitString,
}

#[derive(Clone, Copy, Debug)]
struct SpecialStringInfo {
    kind: SpecialStringCharacter,
    prefix_len: usize,
}

fn get_special_string_info(text: &[u8]) -> SpecialStringInfo {
    if text.is_empty() {
        return SpecialStringInfo {
            kind: SpecialStringCharacter::Standard,
            prefix_len: 0,
        };
    }
    let c = text[0];
    if c == b'\'' {
        return SpecialStringInfo {
            kind: SpecialStringCharacter::Standard,
            prefix_len: 1,
        };
    }
    if text.len() > 1 && text[1] == b'\'' {
        return match c {
            b'N' | b'n' => SpecialStringInfo {
                kind: SpecialStringCharacter::NationalString,
                prefix_len: 2,
            },
            b'X' | b'x' => SpecialStringInfo {
                kind: SpecialStringCharacter::HexadecimalString,
                prefix_len: 2,
            },
            b'B' | b'b' => SpecialStringInfo {
                kind: SpecialStringCharacter::BitString,
                prefix_len: 2,
            },
            b'E' | b'e' => SpecialStringInfo {
                kind: SpecialStringCharacter::EscapeString,
                prefix_len: 2,
            },
            _ => SpecialStringInfo {
                kind: SpecialStringCharacter::Standard,
                prefix_len: 1,
            },
        };
    }
    SpecialStringInfo {
        kind: SpecialStringCharacter::Standard,
        prefix_len: 1,
    }
}

fn is_single_quoted_string_literal(text: &[u8], info: &SpecialStringInfo) -> bool {
    if info.prefix_len == 0 {
        return false;
    }
    let minimum_literal_length = info.prefix_len + 1;
    if text.len() < minimum_literal_length {
        return false;
    }
    let opening_quote_position = info.prefix_len - 1;
    if text[opening_quote_position] != b'\'' {
        return false;
    }
    *text.last().unwrap() == b'\''
}

fn try_get_dollar_quote_delimiter(token: &Token) -> bool {
    if token.unterminated || token.text.is_empty() || token.text.as_bytes()[0] != b'$' {
        return false;
    }
    let bytes = token.text.as_bytes();
    let delimiter_end = match bytes[1..].iter().position(|&b| b == b'$') {
        Some(pos) => pos + 1, // index of second '$'
        None => return false,
    };
    let delimiter_length = delimiter_end + 1;
    let minimum_literal_length = delimiter_length * 2;
    if bytes.len() < minimum_literal_length {
        return false;
    }
    let delimiter = &bytes[..delimiter_length];
    bytes.len() >= delimiter.len() && bytes.ends_with(delimiter)
}

fn is_string_literal(token: &Token, string_info: &SpecialStringInfo) -> bool {
    is_single_quoted_string_literal(token.text.as_bytes(), string_info)
        || try_get_dollar_quote_delimiter(token)
}

fn is_name_part(token: &Token) -> bool {
    if token.text.is_empty() {
        return false;
    }
    match token.token_type {
        TokenType::Keyword | TokenType::Identifier | TokenType::NumberLiteral => true,
        TokenType::Operator => token.text == "." || token.text == "-",
        _ => false,
    }
}

fn is_dotted_name(text: &[u8]) -> bool {
    let mut label_count = 0usize;
    let mut word_length = 0usize;
    for i in 0..=text.len() {
        let c = if i < text.len() { text[i] } else { b'.' };
        if c == b'.' || c == b'-' {
            if word_length == 0 {
                return false;
            }
            word_length = 0;
            if c == b'.' {
                label_count += 1;
            }
            continue;
        }
        if !is_alpha(c) && !is_digit(c) && c != b'_' && c < 0x80 {
            return false;
        }
        word_length += 1;
    }
    label_count >= 2
}

pub struct MatchState<'a> {
    pub spec: &'a GrammarSpec,
    pub profile: DialectProfile,
    pub tokens: &'a [Token],
    pub pool: Vec<Node>,
    pub memo: HashMap<u64, MemoResult>,
    pub pos: usize,
    /// Furthest token position reached by any atomic matcher (used only to
    /// report a deterministic byte offset for generic syntax errors).
    pub furthest: usize,
}

impl<'a> MatchState<'a> {
    pub fn new(spec: &'a GrammarSpec, tokens: &'a [Token]) -> Self {
        Self::new_with_profile(spec, tokens, DialectProfile::DuckDb)
    }

    pub fn new_with_profile(
        spec: &'a GrammarSpec,
        tokens: &'a [Token],
        profile: DialectProfile,
    ) -> Self {
        let mut memo = HashMap::new();
        memo.reserve(256);
        Self {
            spec,
            profile,
            tokens,
            pool: Vec::new(),
            memo,
            pos: 0,
            furthest: 0,
        }
    }

    fn record_pos(&mut self) {
        if self.pos > self.furthest {
            self.furthest = self.pos;
        }
    }

    pub fn current(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.pool[id]
    }

    pub fn make_node(
        &mut self,
        kind: NodeKind,
        aux: u32,
        begin_tok: usize,
        end_tok: usize,
        children: Vec<NodeId>,
    ) -> NodeId {
        let id = self.pool.len();
        self.pool.push(Node::new(kind, 0, aux, begin_tok, end_tok, children));
        id
    }

    pub fn make_sequence(&mut self, children: &[NodeId]) -> NodeId {
        let mut begin_tok = 0usize;
        let mut end_tok = 0usize;
        let mut any = false;
        for &child in children {
            let node = &self.pool[child];
            if !any {
                begin_tok = node.begin_tok;
                end_tok = node.end_tok;
                any = true;
            } else {
                end_tok = node.end_tok;
            }
        }
        self.make_node(NodeKind::Sequence, 0, begin_tok, end_tok, children.to_vec())
    }

    pub fn make_choice(&mut self, alt_index: usize, child: NodeId) -> NodeId {
        let (begin_tok, end_tok) = {
            let node = &self.pool[child];
            (node.begin_tok, node.end_tok)
        };
        self.make_node(
            NodeKind::Choice,
            alt_index as u32,
            begin_tok,
            end_tok,
            vec![child],
        )
    }

    pub fn make_optional(&mut self, child: Option<NodeId>) -> NodeId {
        let mut children = Vec::new();
        let (begin_tok, end_tok) = if let Some(child) = child {
            let node = &self.pool[child];
            let span = (node.begin_tok, node.end_tok);
            children.push(child);
            span
        } else {
            (0, 0)
        };
        self.make_node(NodeKind::Optional, 0, begin_tok, end_tok, children)
    }

    pub fn make_repeat(&mut self, children: &[NodeId]) -> NodeId {
        let (begin_tok, end_tok) = if children.is_empty() {
            (0, 0)
        } else {
            let begin = self.pool[children[0]].begin_tok;
            let end = self.pool[*children.last().unwrap()].end_tok;
            (begin, end)
        };
        self.make_node(NodeKind::Repeat, 0, begin_tok, end_tok, children.to_vec())
    }

    pub fn make_optional_repeat(&mut self, children: &[NodeId]) -> NodeId {
        let (begin_tok, end_tok) = if children.is_empty() {
            (0, 0)
        } else {
            let begin = self.pool[children[0]].begin_tok;
            let end = self.pool[*children.last().unwrap()].end_tok;
            (begin, end)
        };
        self.make_node(
            NodeKind::OptionalRepeat,
            0,
            begin_tok,
            end_tok,
            children.to_vec(),
        )
    }

    pub fn make_rule(
        &mut self,
        rule_id: u32,
        body: NodeId,
        begin_tok: usize,
        end_tok: usize,
    ) -> NodeId {
        let id = self.make_node(NodeKind::Rule, 0, begin_tok, end_tok, vec![body]);
        self.pool[id].rule_id = rule_id;
        id
    }

    pub fn flat_child(&self, node: NodeId) -> Option<NodeId> {
        self.pool[node].children.first().copied()
    }

    // Atomic matchers (all restore pos on failure; return Ok(None) on failure).
    pub fn match_literal(&mut self, literal_id: u16) -> Result<Option<NodeId>, ParseError> {
        let ok = match self.current() {
            Some(token) => token.literal.id == literal_id && literal_id != 0,
            None => false,
        };
        if !ok {
            return Ok(None);
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Literal,
            literal_id as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_literal_set(&mut self, ids: &[u16]) -> Result<Option<NodeId>, ParseError> {
        let id = match self.current() {
            Some(token) if token.literal.id != 0 && !ids.is_empty() => token.literal.id,
            _ => return Ok(None),
        };
        if ids.binary_search(&id).is_err() {
            return Ok(None);
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Literal,
            id as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_identifier(
        &mut self,
        state: SuggestionState,
    ) -> Result<Option<NodeId>, ParseError> {
        let allowed = match self.current() {
            Some(token) => {
                let allowed_keyword = !token.literal.is_keyword()
                    || token.literal.has_any_flags(identifier_mask(state));
                allowed_keyword && is_identifier(token.text.as_bytes(), state, self.profile)
            }
            None => false,
        };
        if !allowed {
            return Ok(None);
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::Identifier as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_reserved_identifier(
        &mut self,
        state: SuggestionState,
    ) -> Result<Option<NodeId>, ParseError> {
        // ReservedIdentifierMatcher intentionally skips the keyword category
        // filter; IsIdentifier still rejects number-like and non-keyword
        // starting tokens.
        let ok = match self.current() {
            Some(token) => is_identifier(token.text.as_bytes(), state, self.profile),
            None => false,
        };
        if !ok {
            return Ok(None);
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::ReservedIdentifier as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_number_literal(&mut self) -> Result<Option<NodeId>, ParseError> {
        let (text, offset) = match self.current() {
            Some(token) => (token.text.clone(), token.offset),
            None => return Ok(None),
        };
        let bytes = text.as_bytes();
        if bytes.is_empty() || !character_is_initial_number(bytes[0]) {
            return Ok(None);
        }
        if bytes.len() == 1 && bytes[0] == b'.' {
            return Ok(None);
        }
        let mut scientific_notation = false;
        let mut has_dot = bytes[0] == b'.';
        for &b in bytes.iter().skip(1) {
            if b == b'.' {
                if has_dot || scientific_notation {
                    return Ok(None);
                }
                has_dot = true;
            }
            if character_is_scientific(b) {
                if scientific_notation {
                    return Err(ParseError::new(
                        "Already found scientific notation",
                        offset,
                        true,
                    ));
                }
                scientific_notation = true;
            }
            if scientific_notation && (b == b'+' || b == b'-') {
                continue;
            }
            if !character_is_number(b) {
                return Ok(None);
            }
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::NumberLiteral as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_string_literal(&mut self) -> Result<Option<NodeId>, ParseError> {
        let token = match self.current() {
            Some(token) => token,
            None => return Ok(None),
        };
        let start_idx = self.pos;
        let string_info = get_special_string_info(token.text.as_bytes());
        let allows_continuation =
            is_single_quoted_string_literal(token.text.as_bytes(), &string_info);
        if !is_string_literal(token, &string_info) {
            return Ok(None);
        }
        self.pos += 1;
        self.record_pos();
        if allows_continuation {
            loop {
                let next = match self.current() {
                    Some(next) => next,
                    None => break,
                };
                if !next.preceded_by_newline {
                    break;
                }
                if next.preceded_by_block_comment {
                    break;
                }
                if next.token_type != TokenType::StringLiteral {
                    break;
                }
                let continuation_info = get_special_string_info(next.text.as_bytes());
                if continuation_info.kind != SpecialStringCharacter::Standard {
                    break;
                }
                if !is_single_quoted_string_literal(next.text.as_bytes(), &continuation_info) {
                    break;
                }
                self.pos += 1;
                self.record_pos();
            }
        }
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::StringLiteral as u32,
            start_idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_dotted_name(&mut self) -> Result<Option<NodeId>, ParseError> {
        let (start_offset,) = match self.current() {
            Some(token) => (token.offset,),
            None => return Ok(None),
        };
        let start_idx = self.pos;
        let mut pos = start_idx;
        let mut end_offset = start_offset;
        let mut text = String::new();
        let mut token_count = 0usize;
        loop {
            let next = match self.tokens.get(pos) {
                Some(next) => next,
                None => break,
            };
            if next.offset != end_offset || !is_name_part(next) {
                break;
            }
            text.push_str(&next.text);
            end_offset = next.offset + next.length;
            pos += 1;
            if pos > self.furthest {
                self.furthest = pos;
            }
            token_count += 1;
        }
        if token_count == 0 || !is_dotted_name(text.as_bytes()) {
            self.pos = start_idx;
            return Ok(None);
        }
        self.pos = pos;
        if self.pos > self.furthest {
            self.furthest = self.pos;
        }
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::DottedName as u32,
            start_idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_operator(&mut self, all_operators: bool) -> Result<Option<NodeId>, ParseError> {
        let text = match self.current() {
            Some(token) => token.text.as_bytes(),
            None => return Ok(None),
        };
        if !all_operators && has_special_precedence(text) {
            return Ok(None);
        }
        for &c in text {
            if !character_is_operator(c) {
                return Ok(None);
            }
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::Operator as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn match_end_of_input(&mut self) -> Result<Option<NodeId>, ParseError> {
        let ok = match self.current() {
            Some(token) => token.token_type == TokenType::EndOfInput,
            None => false,
        };
        if !ok {
            return Ok(None);
        }
        let idx = self.pos;
        self.pos += 1;
        self.record_pos();
        Ok(Some(self.make_node(
            NodeKind::Atom,
            AtomKind::EndOfInput as u32,
            idx,
            self.pos,
            Vec::new(),
        )))
    }

    pub fn memo_lookup(&self, rule_id: u32, token_pos: usize) -> Option<MemoResult> {
        let key = ((rule_id as u64) << 32) | token_pos as u64;
        self.memo.get(&key).copied()
    }

    pub fn memo_store(&mut self, rule_id: u32, token_pos: usize, node: Option<NodeId>, end_pos: usize) {
        let key = ((rule_id as u64) << 32) | token_pos as u64;
        self.memo.insert(key, MemoResult { node, end_pos });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize_sql;
    use crate::types::{GrammarSpec, LiteralEntry, Node};

    static LITERALS: [LiteralEntry; 4] = [
        LiteralEntry {
            text: "from",
            id: 1,
            flags: 0,
        },
        LiteralEntry {
            text: "select",
            id: 2,
            flags: KEYWORD_UNRESERVED,
        },
        LiteralEntry {
            text: "table",
            id: 4,
            flags: KEYWORD_UNRESERVED,
        },
        LiteralEntry {
            text: "where",
            id: 5,
            flags: KEYWORD_UNRESERVED,
        },
    ];
    static RULE_NAMES: [&str; 0] = [];
    static SPEC: GrammarSpec = GrammarSpec {
        literals: &LITERALS,
        max_literal_length: 6,
        rule_names: &RULE_NAMES,
    };

    fn state_for(sql: &str) -> (Vec<Token>, MatchState<'static>) {
        let tokens = tokenize_sql(sql, &SPEC).unwrap();
        // Leak to keep test MatchState lifetimes simple while it borrows tokens.
        let leaked: &'static [Token] = Box::leak(tokens.into_boxed_slice());
        (leaked.to_vec(), MatchState::new(&SPEC, leaked))
    }

    #[test]
    fn identifier_masks_follow_keyword_categories() {
        assert_eq!(identifier_mask(SuggestionState::BareLabel), KEYWORD_BARE_LABEL);
        assert_eq!(
            identifier_mask(SuggestionState::TypeName),
            KEYWORD_UNRESERVED | KEYWORD_TYPE_NAME
        );
        assert_eq!(
            identifier_mask(SuggestionState::ScalarFunctionName),
            KEYWORD_UNRESERVED | KEYWORD_TYPE_FUNC
        );
        assert_eq!(
            identifier_mask(SuggestionState::TableName),
            KEYWORD_UNRESERVED | KEYWORD_COL_NAME
        );
    }

    #[test]
    fn identifier_matcher_respects_keyword_flags_and_quotes() {
        let (_t, mut s) = state_for("SELECT \"abc\" `d` 'lit'");
        assert!(s.match_identifier(SuggestionState::TableName).unwrap().is_some());
        assert_eq!(s.pos, 1); // SELECT keyword is not in mask for TableName? flags UNRESERVED so allowed actually
        // Move to quoted identifier.
        s.pos = 1;
        assert!(s.match_identifier(SuggestionState::TableName).unwrap().is_some());
        assert_eq!(s.pos, 2);
        assert!(s.match_identifier(SuggestionState::TableName).unwrap().is_some());
        assert_eq!(s.pos, 3);
        // Single-quoted literal is only accepted in TableName/FileName state.
        s.pos = 3;
        assert!(s.match_identifier(SuggestionState::TableName).unwrap().is_some());
        s.pos = 3;
        assert!(s.match_identifier(SuggestionState::Variable).unwrap().is_none());
    }

    #[test]
    fn reserved_identifier_matcher_skips_keyword_flags() {
        let (_t, mut s) = state_for("SELECT abc");
        // ReservedIdentifierMatcher doesn't filter on keyword flags; SELECT is
        // is_identifier? It is keyword-text starting alpha, so accepted.
        assert!(s
            .match_reserved_identifier(SuggestionState::Variable)
            .unwrap()
            .is_some());
        assert_eq!(s.pos, 1);
    }

    #[test]
    fn number_literal_matcher_accepts_and_rejects_forms() {
        let cases = [
            ("1", true),
            ("1.5", true),
            (".5", true),
            ("1e5", true),
            ("1e+5", true),
            ("1_000", true),
            (".", false),
            ("1.2.3", false),
            ("x", false),
        ];
        for (text, expected) in cases {
            let (_t, mut s) = state_for(text);
            let result = s.match_number_literal().unwrap().is_some();
            assert_eq!(result, expected, "number literal {:?}", text);
        }
        let (_t, mut s) = state_for("1e5e6");
        let err = s.match_number_literal().unwrap_err();
        assert_eq!(err.message, "Already found scientific notation");
        assert_eq!(err.offset, 0);
    }

    #[test]
    fn string_literal_matcher_prefixes_dollar_and_continuation() {
        for sql in [
            "'abc'",
            "E'abc'",
            "N'abc'",
            "X'ff'",
            "B'01'",
            "$$dollar$$",
            "$tag$a$tag$",
        ] {
            let (_t, mut s) = state_for(sql);
            assert!(
                s.match_string_literal().unwrap().is_some(),
                "string literal {:?}",
                sql
            );
        }
        let (_t, mut s) = state_for("1");
        assert!(s.match_string_literal().unwrap().is_none());
        // Adjacent continuation across newline.
        let (_t, mut s) = state_for("'a'\n'b'");
        let node = s.match_string_literal().unwrap().unwrap();
        assert_eq!(s.pool[node].begin_tok, 0);
        assert_eq!(s.pool[node].end_tok, 2);
        assert_eq!(s.pos, 2);
        // Block comment between prevents continuation.
        let (_t, mut s) = state_for("'a' /* c */\n'b'");
        let node = s.match_string_literal().unwrap().unwrap();
        assert_eq!(s.pool[node].begin_tok, 0);
        assert_eq!(s.pool[node].end_tok, 1);
        assert_eq!(s.pos, 1);
    }

    #[test]
    fn dotted_name_matcher_requires_contiguous_tokens_and_two_labels() {
        let (_t, mut s) = state_for("a.b.c");
        let node = s.match_dotted_name().unwrap().unwrap();
        assert_eq!(s.pool[node].kind, NodeKind::Atom);
        assert_eq!(s.pool[node].aux, AtomKind::DottedName as u32);
        assert_eq!(s.pos, 5);
        let (_t, mut s) = state_for("a.b");
        assert!(s.match_dotted_name().unwrap().is_some());
        let (_t, mut s) = state_for("a");
        assert!(s.match_dotted_name().unwrap().is_none());
        assert_eq!(s.pos, 0);
    }

    #[test]
    fn operator_matcher_special_precedence() {
        for (op, all) in [
            ("=", false),
            ("+", true),
            ("+", false),
            ("<=", true),
            ("<=", false),
            ("->", false),
            ("!~~*", false),
            ("!~~*", true),
        ] {
            let (_t, mut s) = state_for(op);
            let result = s.match_operator(all).unwrap().is_some();
            let expected = all || !has_special_precedence(op.as_bytes());
            assert_eq!(result, expected, "operator {:?} all={}", op, all);
        }
    }

    #[test]
    fn end_of_input_and_literal_matchers() {
        let (_t, mut s) = state_for("SELECT");
        assert!(s.match_literal(2).unwrap().is_some());
        assert_eq!(s.pool[0].kind, NodeKind::Literal);
        assert_eq!(s.pool[0].aux, 2);
        assert!(s.match_literal(2).unwrap().is_none());
        assert!(s.match_literal_set(&[2, 5]).unwrap().is_none());
        assert!(s.match_end_of_input().unwrap().is_some());

        let (_t, mut s2) = state_for("SELECT");
        assert!(s2.match_literal_set(&[2, 5]).unwrap().is_some());
        assert_eq!(s2.pos, 1);
        assert!(s2.match_end_of_input().unwrap().is_some());
        assert_eq!(s2.pos, 2);
    }

    #[test]
    fn node_helpers_match_cpp_semantics() {
        let mut nodes: Vec<Node> = Vec::new();
        nodes.push(Node::new(NodeKind::Literal, 0, 1, 0, 1, vec![]));
        assert_eq!(nodes[0].aux, 1);
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use crate::tokenizer::tokenize_sql_with_profile;
    use crate::types::{DialectProfile, GrammarSpec, LiteralEntry};

    static LITERALS: [LiteralEntry; 0] = [];
    static RULE_NAMES: [&str; 0] = [];
    static SPEC: GrammarSpec = GrammarSpec {
        literals: &LITERALS,
        max_literal_length: 0,
        rule_names: &RULE_NAMES,
    };

    fn state_with_profile(sql: &str, profile: DialectProfile) -> (Vec<Token>, MatchState<'static>) {
        let tokens = tokenize_sql_with_profile(sql, &SPEC, profile).unwrap();
        let leaked: &'static [Token] = Box::leak(tokens.clone().into_boxed_slice());
        (tokens, MatchState::new_with_profile(&SPEC, leaked, profile))
    }

    #[test]
    fn sqlite_profile_accepts_bracket_quoted_identifiers_only_in_sqlite() {
        let (_t, mut sqlite) = state_with_profile("[col one]", DialectProfile::Sqlite);
        assert!(sqlite
            .match_identifier(SuggestionState::Variable)
            .unwrap()
            .is_some());
        assert_eq!(sqlite.pos, 1);
        let (_t, mut duck) = state_with_profile("[col one]", DialectProfile::DuckDb);
        assert!(duck
            .match_identifier(SuggestionState::Variable)
            .unwrap()
            .is_none());
        assert_eq!(duck.pos, 0);
    }
}

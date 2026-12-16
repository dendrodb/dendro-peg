//! Port of DuckDB v2.0.1 PEG tokenizer:
//!   src/parser/peg/tokenizer/base_tokenizer.cpp
//!   src/parser/peg/tokenizer/parser_tokenizer.cpp
//!   src/parser/peg/matcher_token.hpp (token construction/flags)
//! DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

use crate::types::{
    profile_config, DialectProfile, GrammarSpec, LiteralInfo, ParseError, Token, TokenType,
};

#[inline]
fn is_newline(c: u8) -> bool {
    c == b'\n' || c == b'\r'
}

#[inline]
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

#[inline]
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

#[inline]
#[allow(dead_code)]
fn is_alpha(c: u8) -> bool {
    c.is_ascii_alphabetic()
}

#[inline]
#[allow(dead_code)]
fn is_alnum(c: u8) -> bool {
    is_alpha(c) || is_digit(c)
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

#[inline]
fn lower_byte(c: u8) -> u8 {
    if c.is_ascii_uppercase() {
        c + (b'a' - b'A')
    } else {
        c
    }
}

fn is_single_byte_operator(c: u8) -> bool {
    matches!(
        c,
        b'(' | b')' | b'{' | b'}' | b'[' | b']' | b',' | b':' | b'?' | b'$' | b'#'
    )
}

fn character_is_initial_number(c: u8) -> bool {
    is_digit(c) || c == b'.'
}

fn character_is_special_string_character(c: u8) -> bool {
    matches!(c, b'N' | b'n' | b'X' | b'x' | b'E' | b'e' | b'B' | b'b')
}

#[allow(dead_code)]
fn character_is_number(c: u8) -> bool {
    if character_is_initial_number(c) {
        return true;
    }
    matches!(c, b'e' | b'E' | b'_')
}

fn character_is_scientific(c: u8) -> bool {
    c == b'e' || c == b'E'
}

fn character_is_control_flow(c: u8) -> bool {
    matches!(c, b'\'' | b';' | b'"' | b'.')
}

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

fn is_valid_dollar_tag_character(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenizeState {
    Standard,
    SingleLineComment,
    MultiLineComment,
    QuotedIdentifier,
    StringLiteral,
    Keyword,
    Numeric,
    Operator,
    DollarQuotedString,
}

fn tokenize_state_to_type(state: TokenizeState) -> TokenType {
    match state {
        TokenizeState::Standard => TokenType::Identifier,
        TokenizeState::SingleLineComment | TokenizeState::MultiLineComment => TokenType::Comment,
        TokenizeState::QuotedIdentifier => TokenType::Identifier,
        TokenizeState::StringLiteral => TokenType::StringLiteral,
        TokenizeState::Keyword => TokenType::Keyword,
        TokenizeState::Numeric => TokenType::NumberLiteral,
        TokenizeState::Operator => TokenType::Operator,
        TokenizeState::DollarQuotedString => TokenType::StringLiteral,
    }
}

fn is_unterminated_state(state: TokenizeState) -> bool {
    matches!(
        state,
        TokenizeState::StringLiteral
            | TokenizeState::QuotedIdentifier
            | TokenizeState::DollarQuotedString
    )
}

fn skip_tokenizer_bytes(sql: &[u8], mut pos: usize, first: u8, second: u8) -> usize {
    // Equivalent to DuckDB's SIMD-assisted SkipTokenizerBytes: scan until the
    // first occurrence of first/second, or the final byte of the input.
    let end = sql.len().saturating_sub(1);
    while pos < end && sql[pos] != first && sql[pos] != second {
        pos += 1;
    }
    pos
}

fn is_empty_quoted_identifier(
    sql: &[u8],
    start: usize,
    end: usize,
    token_type: TokenType,
) -> bool {
    if token_type != TokenType::Identifier || end != start + 2 {
        return false;
    }
    (sql.get(start) == Some(&b'"') && sql.get(start + 1) == Some(&b'"'))
        || (sql.get(start) == Some(&b'`') && sql.get(start + 1) == Some(&b'`'))
        || (sql.get(start) == Some(&b'[') && sql.get(start + 1) == Some(&b']'))
}

struct ParserTokenizer<'a> {
    sql: &'a [u8],
    spec: &'a GrammarSpec,
    profile: DialectProfile,
    tokens: Vec<Token>,
    has_block_comment: bool,
    last_block_comment_position: usize,
}

impl<'a> ParserTokenizer<'a> {
    fn new_with_profile(sql: &'a [u8], spec: &'a GrammarSpec, profile: DialectProfile) -> Self {
        Self {
            sql,
            spec,
            profile,
            tokens: Vec::new(),
            has_block_comment: false,
            last_block_comment_position: 0,
        }
    }

    /// Lexer-profile bracket-token disambiguation.
    ///
    /// SQLite treats any `[ ... ]` as a delimited identifier.  DuckDB uses
    /// `[` / `]` for list literals and slice indexing.  In the SQLite superset
    /// profile we emit a bracket-quoted identifier unless the bracketed text
    /// contains DuckDB list/slice punctuation (`,` or `:`), in which case the
    /// standard DuckDB bracket tokenization is kept.  This is a deterministic
    /// lexer-profile rule, not a parser branch.
    fn should_tokenize_bracket_identifier(&self, pos: usize) -> bool {
        if !profile_config(self.profile).bracket_identifiers {
            return false;
        }
        let len = self.sql.len();
        let mut idx = pos + 1;
        while idx < len && self.sql[idx] != b']' {
            idx += 1;
        }
        if idx >= len {
            // Let the quoted-identifier state produce the unterminated error.
            return true;
        }
        let content = &self.sql[pos + 1..idx];
        // Empty brackets are DuckDB array bounds (`INT[]`), not identifiers.
        !content.is_empty() && !(content.contains(&b',') || content.contains(&b':'))
    }

    fn slice_text(&self, start: usize, end: usize) -> String {
        String::from_utf8(self.sql[start..end].to_vec())
            .expect("tokenizer slice must be valid UTF-8")
    }

    fn push_token(
        &mut self,
        start: usize,
        end: usize,
        token_type: TokenType,
        unterminated: bool,
    ) -> Result<(), ParseError> {
        if token_type == TokenType::Comment && unterminated {
            let comment = String::from_utf8_lossy(&self.sql[start..end]);
            return Err(ParseError::new(
                format!("unterminated /* comment at or near \"{}\"", comment),
                start,
                true,
            ));
        }
        if is_empty_quoted_identifier(self.sql, start, end, token_type) {
            return Err(ParseError::new(
                "zero-length delimited identifier",
                start,
                true,
            ));
        }
        // TokenizerBehavior::PushToken
        if token_type == TokenType::Comment {
            if end >= start + 2
                && self.sql.get(start) == Some(&b'/')
                && self.sql.get(start + 1) == Some(&b'*')
            {
                self.has_block_comment = true;
                self.last_block_comment_position = start;
            }
            return Ok(());
        }
        if start >= end {
            return Ok(());
        }
        let token = Token {
            token_type,
            text: self.slice_text(start, end),
            offset: start,
            length: end - start,
            unterminated,
            preceded_by_newline: false,
            preceded_by_block_comment: false,
            literal: LiteralInfo::default(),
        };
        self.tokens.push(token);
        if self.tokens.len() < 2 {
            return Ok(());
        }
        let previous_index = self.tokens.len() - 2;
        let previous_token_end =
            self.tokens[previous_index].offset + self.tokens[previous_index].length;
        let last = self.tokens.last_mut().unwrap();
        if self.has_block_comment
            && self.last_block_comment_position >= previous_token_end
            && self.last_block_comment_position < start
        {
            last.preceded_by_block_comment = true;
        }
        let mut pos = previous_token_end;
        while pos < start {
            if is_newline(self.sql[pos]) {
                last.preceded_by_newline = true;
                break;
            }
            pos += 1;
        }
        Ok(())
    }

    fn push_direct(&mut self, text: String, offset: usize, token_type: TokenType) {
        let length = text.len();
        self.tokens.push(Token {
            token_type,
            text,
            offset,
            length,
            unterminated: false,
            preceded_by_newline: false,
            preceded_by_block_comment: false,
            literal: LiteralInfo::default(),
        });
    }

    fn on_statement_end(&mut self, pos: usize) {
        // ParserTokenizerBehavior: always emit ';' as a TERMINATOR token.
        self.push_direct(";".to_string(), pos, TokenType::Terminator);
    }

    fn on_last_token(
        &mut self,
        mut state: TokenizeState,
        last_word: String,
        last_pos: usize,
    ) -> Result<(), ParseError> {
        match state {
            TokenizeState::StringLiteral => {
                return Err(ParseError::new(
                    "unterminated string literal",
                    last_pos,
                    true,
                ));
            }
            TokenizeState::QuotedIdentifier => {
                return Err(ParseError::new(
                    "unterminated quoted identifier",
                    last_pos,
                    true,
                ));
            }
            _ => {}
        }
        // TokenizerBehavior::OnLastToken
        if last_word.is_empty() {
            return Ok(());
        }
        if state == TokenizeState::Keyword && !self.is_keyword(&last_word) {
            state = TokenizeState::Standard;
        }
        let unterminated = is_unterminated_state(state);
        // Direct emplace (does not run PushToken flags), matching upstream.
        self.push_direct(last_word, last_pos, tokenize_state_to_type(state));
        self.tokens.last_mut().unwrap().unterminated = unterminated;
        Ok(())
    }

    fn is_keyword(&self, word: &str) -> bool {
        lookup_literal(self.spec, word.as_bytes()).is_keyword()
    }

    fn is_compound_colon_token(&self, pos: usize) -> Option<usize> {
        if pos + 1 >= self.sql.len() || self.sql[pos] != b':' {
            return None;
        }
        let next = self.sql[pos + 1];
        if next != b':' && next != b'=' {
            return None;
        }
        Some(2)
    }

    fn push_operator_token(&mut self, start: usize, end: usize) -> Result<(), ParseError> {
        let mut end_pos = end;
        let mut has_special = false;
        for pos in start..end_pos {
            let operator_char = self.sql[pos];
            if matches!(
                operator_char,
                b'~' | b'!'
                    | b'@'
                    | b'#'
                    | b'%'
                    | b'^'
                    | b'&'
                    | b'|'
                    | b'`'
                    | b'?'
            ) {
                has_special = true;
                break;
            }
        }
        if !has_special {
            while end_pos > start + 1
                && (self.sql[end_pos - 1] == b'+' || self.sql[end_pos - 1] == b'-')
            {
                end_pos -= 1;
            }
        }
        self.push_token(start, end_pos, TokenType::Operator, false)?;
        for pos in end_pos..end {
            self.push_direct(
                (self.sql[pos] as char).to_string(),
                pos,
                TokenType::Operator,
            );
        }
        Ok(())
    }

    fn tokenize_internal(&mut self) -> Result<bool, ParseError> {
        let len = self.sql.len();
        let mut state = TokenizeState::Standard;
        let mut last_pos = 0usize;
        let mut escape_string = false;
        let mut quoted_identifier_delimiter = b'"';
        let mut quoted_identifier_close = b'"';
        let mut dollar_quote_marker = String::new();
        let mut multi_line_comment_depth = 0usize;

        let mut i = 0usize;
        while i < len {
            let mut c = self.sql[i];
            match state {
                TokenizeState::Standard => {
                    if c == b'\'' {
                        state = TokenizeState::StringLiteral;
                        last_pos = i;
                        escape_string = false;
                    } else if c == b'"' || c == b'`' {
                        state = TokenizeState::QuotedIdentifier;
                        quoted_identifier_delimiter = c;
                        quoted_identifier_close = c;
                        last_pos = i;
                    } else if c == b'['
                        && self.profile == DialectProfile::Sqlite
                        && self.should_tokenize_bracket_identifier(i)
                    {
                        state = TokenizeState::QuotedIdentifier;
                        quoted_identifier_delimiter = b'[';
                        quoted_identifier_close = b']';
                        last_pos = i;
                    } else if c == b';' {
                        self.on_statement_end(i);
                        last_pos = i + 1;
                    } else if c == b'$' {
                        if i + 1 >= len {
                            // break
                        } else if is_digit(self.sql[i + 1]) {
                            self.push_direct("$".to_string(), i, TokenType::Operator);
                        } else {
                            last_pos = i;
                            let mut next_dollar = 0usize;
                            let mut idx = i + 1;
                            while idx < len {
                                if self.sql[idx] == b'$' {
                                    next_dollar = idx;
                                    break;
                                }
                                if !is_valid_dollar_tag_character(self.sql[idx]) {
                                    break;
                                }
                                idx += 1;
                            }
                            if next_dollar == 0 {
                                self.push_direct("$".to_string(), i, TokenType::Operator);
                            } else {
                                state = TokenizeState::DollarQuotedString;
                                last_pos = i;
                                i = next_dollar;
                                if i < len {
                                    let dollar_marker_start = last_pos + 1;
                                    dollar_quote_marker =
                                        self.slice_text(dollar_marker_start, i);
                                }
                            }
                        }
                    } else if c == b'-' && i + 1 < len && self.sql[i + 1] == b'-' {
                        i += 1;
                        state = TokenizeState::SingleLineComment;
                    } else if c == b'/' && i + 1 < len && self.sql[i + 1] == b'*' {
                        i += 1;
                        state = TokenizeState::MultiLineComment;
                        multi_line_comment_depth = 1;
                    } else if is_space(c) {
                        last_pos = i + 1;
                    } else if let Some(token_length) = self.is_compound_colon_token(i) {
                        if i + token_length < len
                            && character_is_operator(self.sql[i + token_length])
                        {
                            state = TokenizeState::Operator;
                            last_pos = i;
                        } else {
                            let text = self.slice_text(i, i + token_length);
                            self.push_direct(text, last_pos, TokenType::Operator);
                            i += token_length - 1;
                            last_pos = i + 1;
                        }
                    } else if is_single_byte_operator(c) {
                        self.push_direct(
                            (c as char).to_string(),
                            last_pos,
                            TokenType::Operator,
                        );
                        last_pos = i + 1;
                    } else if character_is_initial_number(c)
                        && (c != b'.'
                            || (i + 1 < len && is_digit(self.sql[i + 1])))
                    {
                        state = TokenizeState::Numeric;
                        last_pos = i;
                    } else if c == b'.' {
                        self.push_direct(".".to_string(), last_pos, TokenType::Operator);
                        last_pos = i + 1;
                    } else if character_is_special_string_character(c)
                        && i + 1 < len
                        && self.sql[i + 1] == b'\''
                    {
                        state = TokenizeState::StringLiteral;
                        last_pos = i;
                        if c == b'E' || c == b'e' {
                            escape_string = true;
                        }
                        i += 1;
                    } else if string_util_is_operator(c) {
                        state = TokenizeState::Operator;
                        last_pos = i;
                    } else {
                        state = TokenizeState::Keyword;
                        last_pos = i;
                    }
                }
                TokenizeState::Numeric => {
                    let mut stay_numeric = false;
                    if character_is_initial_number(c) {
                        stay_numeric = true;
                    } else if c == b'_'
                        && i >= 1
                        && is_digit(self.sql[i - 1])
                        && i + 1 < len
                        && is_digit(self.sql[i + 1])
                    {
                        stay_numeric = true;
                    } else if character_is_scientific(c)
                        && !character_is_scientific(self.sql[i - 1])
                    {
                        if is_digit(self.sql[last_pos]) {
                            stay_numeric = true;
                        } else if is_digit(self.sql[i - 1]) {
                            stay_numeric = true;
                        }
                    }
                    if !stay_numeric && (c == b'+' || c == b'-') {
                        if character_is_scientific(self.sql[i - 1]) {
                            stay_numeric = true;
                        }
                    }
                    if !stay_numeric {
                        while !character_is_initial_number(self.sql[i - 1]) {
                            i -= 1;
                        }
                        self.push_token(last_pos, i, TokenType::NumberLiteral, false)?;
                        state = TokenizeState::Standard;
                        last_pos = i;
                        // C++ does --i then loop ++i -> reprocess same index.
                        continue;
                    }
                }
                TokenizeState::Operator => {
                    if c == b'-' && i + 1 < len && self.sql[i + 1] == b'-' {
                        self.push_operator_token(last_pos, i)?;
                        state = TokenizeState::Standard;
                        last_pos = i;
                        continue;
                    }
                    if c == b'/' && i + 1 < len && self.sql[i + 1] == b'*' {
                        self.push_operator_token(last_pos, i)?;
                        state = TokenizeState::Standard;
                        last_pos = i;
                        continue;
                    }
                    if !character_is_operator(c) {
                        self.push_operator_token(last_pos, i)?;
                        state = TokenizeState::Standard;
                        last_pos = i;
                        continue;
                    }
                }
                TokenizeState::Keyword => {
                    if c != b'$' && !character_is_keyword(c) {
                        let word = self.slice_text(last_pos, i);
                        let token_type = if self.is_keyword(&word) {
                            TokenType::Keyword
                        } else {
                            TokenType::Identifier
                        };
                        self.push_token(last_pos, i, token_type, false)?;
                        state = TokenizeState::Standard;
                        last_pos = i;
                        continue;
                    }
                }
                TokenizeState::StringLiteral => {
                    i = skip_tokenizer_bytes(self.sql, i, b'\'', b'\\');
                    c = self.sql[i];
                    if c == b'\\' && i + 1 < len && escape_string {
                        i += 1;
                    } else if c == b'\'' {
                        if i + 1 < len && self.sql[i + 1] == b'\'' {
                            i += 1;
                        } else {
                            self.push_token(last_pos, i + 1, TokenType::StringLiteral, false)?;
                            last_pos = i + 1;
                            escape_string = false;
                            state = TokenizeState::Standard;
                        }
                    }
                }
                TokenizeState::QuotedIdentifier => {
                    i = skip_tokenizer_bytes(
                        self.sql,
                        i,
                        quoted_identifier_close,
                        quoted_identifier_close,
                    );
                    c = self.sql[i];
                    if c == quoted_identifier_close {
                        if quoted_identifier_close == quoted_identifier_delimiter
                            && i + 1 < len
                            && self.sql[i + 1] == quoted_identifier_delimiter
                        {
                            i += 1;
                        } else {
                            self.push_token(last_pos, i + 1, TokenType::Identifier, false)?;
                            last_pos = i + 1;
                            state = TokenizeState::Standard;
                        }
                    }
                }
                TokenizeState::SingleLineComment => {
                    i = skip_tokenizer_bytes(self.sql, i, b'\n', b'\r');
                    c = self.sql[i];
                    if c == b'\n' || c == b'\r' {
                        self.push_token(last_pos, i + 1, TokenType::Comment, false)?;
                        last_pos = i + 1;
                        state = TokenizeState::Standard;
                    }
                }
                TokenizeState::MultiLineComment => {
                    i = skip_tokenizer_bytes(self.sql, i, b'/', b'*');
                    c = self.sql[i];
                    if c == b'/' && i + 1 < len && self.sql[i + 1] == b'*' {
                        i += 1;
                        multi_line_comment_depth += 1;
                    } else if c == b'*' && i + 1 < len && self.sql[i + 1] == b'/' {
                        i += 1;
                        multi_line_comment_depth -= 1;
                        if multi_line_comment_depth == 0 {
                            self.push_token(last_pos, i + 1, TokenType::Comment, false)?;
                            last_pos = i + 1;
                            state = TokenizeState::Standard;
                        }
                    }
                }
                TokenizeState::DollarQuotedString => {
                    i = skip_tokenizer_bytes(self.sql, i, b'$', b'$');
                    c = self.sql[i];
                    if c != b'$' {
                        // break
                    } else if i + 1 >= len {
                        // break
                    } else {
                        let start = i + 1;
                        let mut end = start;
                        while end < len && self.sql[end] != b'$' {
                            end += 1;
                        }
                        let matched = if end >= len {
                            false
                        } else if end - start != dollar_quote_marker.len() {
                            false
                        } else {
                            &self.sql[start..end] == dollar_quote_marker.as_bytes()
                        };
                        if matched {
                            self.push_token(last_pos, end + 1, TokenType::StringLiteral, false)?;
                            dollar_quote_marker.clear();
                            state = TokenizeState::Standard;
                            i = end;
                            last_pos = i + 1;
                        }
                    }
                }
            }
            i += 1;
        }

        match state {
            TokenizeState::SingleLineComment => {
                self.push_token(last_pos, len, TokenType::Comment, false)?;
                return Ok(false);
            }
            TokenizeState::MultiLineComment => {
                self.push_token(last_pos, len, TokenType::Comment, true)?;
                return Ok(false);
            }
            TokenizeState::Operator => {
                self.push_operator_token(last_pos, len)?;
                return Ok(true);
            }
            TokenizeState::DollarQuotedString => {
                self.push_token(last_pos, len, TokenType::StringLiteral, true)?;
                return Ok(false);
            }
            _ => {}
        }
        let last_word = self.slice_text(last_pos, len);
        self.on_last_token(state, last_word, last_pos)?;
        Ok(true)
    }
}

/// Case-insensitive literal-table lookup, matching DuckDB's generated
/// `GrammarLiteralTable` binary search.
pub fn lookup_literal(spec: &GrammarSpec, data: &[u8]) -> LiteralInfo {
    if data.len() > spec.max_literal_length || spec.literals.is_empty() {
        return LiteralInfo::default();
    }
    let mut lo = 0usize;
    let mut hi = spec.literals.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = &spec.literals[mid];
        let entry_bytes = entry.text.as_bytes();
        let min_len = data.len().min(entry_bytes.len());
        let mut cmp: i32 = 0;
        for i in 0..min_len {
            let a = lower_byte(data[i]);
            let b = entry_bytes[i];
            if a < b {
                cmp = -1;
                break;
            }
            if a > b {
                cmp = 1;
                break;
            }
        }
        if cmp == 0 {
            if data.len() < entry_bytes.len() {
                cmp = -1;
            } else if data.len() > entry_bytes.len() {
                cmp = 1;
            }
        }
        if cmp == 0 {
            return LiteralInfo {
                id: entry.id,
                flags: entry.flags,
            };
        }
        if cmp < 0 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    LiteralInfo::default()
}

/// Tokenizes normalized SQL exactly like the DuckDB v2.0.1 parser tokenizer,
/// appending an `END_OF_INPUT` sentinel token and filling literal/final-flag
/// fields.
pub fn tokenize_sql(sql: &str, spec: &GrammarSpec) -> Result<Vec<Token>, ParseError> {
    tokenize_sql_with_profile(sql, spec, DialectProfile::DuckDb)
}

/// Profile-aware variant of [`tokenize_sql`]; the profile only gates the
/// explicit lexer extension settings in `PROFILE_CONFIGS`.
pub fn tokenize_sql_with_profile(
    sql: &str,
    spec: &GrammarSpec,
    profile: DialectProfile,
) -> Result<Vec<Token>, ParseError> {
    let bytes = sql.as_bytes();
    let mut tokenizer = ParserTokenizer::new_with_profile(bytes, spec, profile);
    tokenizer.tokenize_internal()?;
    tokenizer.push_direct(String::new(), bytes.len(), TokenType::EndOfInput);
    for token in &mut tokenizer.tokens {
        token.literal = lookup_literal(spec, token.text.as_bytes());
    }
    Ok(tokenizer.tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{LiteralEntry, GrammarSpec};

    static LITERALS: [LiteralEntry; 4] = [
        LiteralEntry {
            text: "from",
            id: 1,
            flags: 0x01,
        },
        LiteralEntry {
            text: "select",
            id: 2,
            flags: 0x01,
        },
        LiteralEntry {
            text: "where",
            id: 3,
            flags: 0x01,
        },
        LiteralEntry {
            text: "x",
            id: 4,
            flags: 0,
        },
    ];
    static RULE_NAMES: [&str; 0] = [];
    static SPEC: GrammarSpec = GrammarSpec {
        literals: &LITERALS,
        max_literal_length: 6,
        rule_names: &RULE_NAMES,
    };

    fn toks(sql: &str) -> Vec<Token> {
        tokenize_sql(sql, &SPEC).unwrap()
    }

    #[test]
    fn keyword_lookup_is_case_insensitive() {
        let info = lookup_literal(&SPEC, b"SeLeCt");
        assert_eq!(info.id, 2);
        assert!(info.is_keyword());
        assert_eq!(lookup_literal(&SPEC, b"selectx").id, 0);
        assert_eq!(lookup_literal(&SPEC, b"where").id, 3);
        assert_eq!(lookup_literal(&SPEC, b"x"), LiteralInfo { id: 4, flags: 0 });
    }

    #[test]
    fn tokenizes_keywords_identifiers_and_sentinel() {
        let tokens = toks("SELECT a FROM x");
        let kinds: Vec<TokenType> = tokens.iter().map(|t| t.token_type).collect();
        assert_eq!(
            kinds,
            vec![
                TokenType::Keyword,
                TokenType::Identifier,
                TokenType::Keyword,
                TokenType::Identifier,
                TokenType::EndOfInput
            ]
        );
        assert_eq!(tokens[0].literal.id, 2);
        assert_eq!(tokens[1].literal.id, 0);
        assert_eq!(tokens[2].literal.id, 1);
        assert_eq!(tokens[3].literal.id, 4);
        assert_eq!(tokens.last().unwrap().offset, 15);
    }

    #[test]
    fn tokenizes_operators_with_trailing_sign_split() {
        let tokens = toks("a+--b");
        // 'a' identifier, '+' operator (trailing + stripped because '--'?), '--' comment
        assert_eq!(tokens[0].token_type, TokenType::Identifier);
        assert_eq!(tokens[0].text, "a");
        assert_eq!(tokens[1].token_type, TokenType::Operator);
        assert_eq!(tokens[1].text, "+");
        assert_eq!(tokens.last().unwrap().token_type, TokenType::EndOfInput);
    }

    #[test]
    fn special_operator_not_trimmed() {
        let tokens = toks("a <=> b");
        let ops: Vec<&str> = tokens
            .iter()
            .filter(|t| t.token_type == TokenType::Operator)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(ops, vec!["<=>"]);
        let tokens = toks("a+-b");
        let ops: Vec<&str> = tokens
            .iter()
            .filter(|t| t.token_type == TokenType::Operator)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(ops, vec!["+", "-"]);
    }

    #[test]
    fn tokenizes_compound_colon_operators() {
        let tokens = toks("a:=b");
        let ops: Vec<&str> = tokens
            .iter()
            .filter(|t| t.token_type == TokenType::Operator)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(ops, vec![":="]);
        let tokens = toks("a::int");
        let ops: Vec<&str> = tokens
            .iter()
            .filter(|t| t.token_type == TokenType::Operator)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(ops, vec!["::"]);
    }

    #[test]
    fn comments_are_excluded_and_track_flags() {
        let tokens = toks("SELECT 1 -- hello\n2 + 3");
        let kinds: Vec<TokenType> = tokens.iter().map(|t| t.token_type).collect();
        assert_eq!(
            kinds,
            vec![
                TokenType::Keyword,
                TokenType::NumberLiteral,
                TokenType::NumberLiteral,
                TokenType::Operator,
                TokenType::NumberLiteral,
                TokenType::EndOfInput
            ]
        );
        assert!(tokens[2].preceded_by_newline);
        assert!(!tokens[2].preceded_by_block_comment);

        let tokens = toks("SELECT 1 /* comment */ 2 x");
        assert_eq!(tokens[2].token_type, TokenType::NumberLiteral);
        assert!(tokens[2].preceded_by_block_comment);
        assert!(!tokens[2].preceded_by_newline);
    }

    #[test]
    fn nested_block_comments() {
        let tokens = toks("SELECT /* a /* b */ c */ 1");
        let kinds: Vec<TokenType> = tokens.iter().map(|t| t.token_type).collect();
        assert_eq!(
            kinds,
            vec![
                TokenType::Keyword,
                TokenType::NumberLiteral,
                TokenType::EndOfInput
            ]
        );
    }

    #[test]
    fn unterminated_block_comment_errors_at_start() {
        let err = tokenize_sql("SELECT /* no end", &SPEC).unwrap_err();
        assert!(err.message.starts_with("unterminated /* comment at or near"));
        assert_eq!(err.offset, 7);
        assert!(err.syntax_error);
    }

    #[test]
    fn unterminated_string_and_quote_errors() {
        let err = tokenize_sql("SELECT 'abc", &SPEC).unwrap_err();
        assert_eq!(err.message, "unterminated string literal");
        assert_eq!(err.offset, 7);
        let err = tokenize_sql("SELECT \"abc", &SPEC).unwrap_err();
        assert_eq!(err.message, "unterminated quoted identifier");
        assert_eq!(err.offset, 7);
        let err = tokenize_sql("SELECT \"\"", &SPEC).unwrap_err();
        assert_eq!(err.message, "zero-length delimited identifier");
        assert_eq!(err.offset, 7);
    }

    #[test]
    fn tokenizes_strings_quotes_and_dollar_quotes() {
        let tokens = toks("'a''b' \"i\"\"d\" $$x$$ $tag$a$b$tag$");
        let texts: Vec<(&str, TokenType)> = tokens
            .iter()
            .map(|t| (t.text.as_str(), t.token_type))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("'a''b'", TokenType::StringLiteral),
                ("\"i\"\"d\"", TokenType::Identifier),
                ("$$x$$", TokenType::StringLiteral),
                ("$tag$a$b$tag$", TokenType::StringLiteral),
                ("", TokenType::EndOfInput),
            ]
        );
    }

    #[test]
    fn numeric_scientific_and_underscores() {
        let tokens = toks("1.5e-3 1_000 .5 1.");
        let nums: Vec<&str> = tokens
            .iter()
            .filter(|t| t.token_type == TokenType::NumberLiteral)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(nums, vec!["1.5e-3", "1_000", ".5", "1."]);
    }

    #[test]
    fn semicolon_emits_terminator_token() {
        let tokens = toks("SELECT 1;");
        let kinds: Vec<TokenType> = tokens.iter().map(|t| t.token_type).collect();
        assert_eq!(
            kinds,
            vec![
                TokenType::Keyword,
                TokenType::NumberLiteral,
                TokenType::Terminator,
                TokenType::EndOfInput
            ]
        );
        assert_eq!(tokens[2].text, ";");
    }

    #[test]
    fn dollar_quote_unterminated_is_flagged() {
        let tokens = toks("SELECT $$abc");
        assert_eq!(tokens[1].token_type, TokenType::StringLiteral);
        assert!(tokens[1].unterminated);
        assert_eq!(tokens[1].text, "$$abc");
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use crate::types::{DialectProfile, LiteralEntry, GrammarSpec};

    // Grammar literal tables are sorted by canonical lowercase text.
    static LITERALS: [LiteralEntry; 2] = [
        LiteralEntry { text: "from", id: 2, flags: 1 },
        LiteralEntry { text: "select", id: 1, flags: 1 },
    ];
    static RULE_NAMES: [&str; 0] = [];
    static SPEC: GrammarSpec = GrammarSpec {
        literals: &LITERALS,
        max_literal_length: 6,
        rule_names: &RULE_NAMES,
    };

    #[test]
    fn sqlite_profile_tokenizes_bracket_identifiers_and_keeps_duckdb_lists() {
        let tokens =
            tokenize_sql_with_profile("SELECT [col one] FROM [users]", &SPEC, DialectProfile::Sqlite)
                .unwrap();
        let texts: Vec<(&str, TokenType)> = tokens
            .iter()
            .map(|t| (t.text.as_str(), t.token_type))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("SELECT", TokenType::Keyword),
                ("[col one]", TokenType::Identifier),
                ("FROM", TokenType::Keyword),
                ("[users]", TokenType::Identifier),
                ("", TokenType::EndOfInput),
            ]
        );
        // The DuckDB profile never emits bracket identifiers.
        let duck = tokenize_sql("SELECT [col one] FROM [users]", &SPEC).unwrap();
        assert_eq!(duck[1].text, "[");
        assert_eq!(duck[1].token_type, TokenType::Operator);
        // DuckDB list/slice punctuation and empty array bounds keep standard
        // bracket tokenization even in the SQLite superset profile.
        for sql in ["SELECT [1,2,3][1:2]", "SELECT x INT[]", "SELECT [a]"] {
            let tokens =
                tokenize_sql_with_profile(sql, &SPEC, DialectProfile::Sqlite).unwrap();
            if sql.contains(',') || sql.contains(':') || sql.contains("[]") {
                assert!(tokens.iter().any(|t| t.text == "["), "sql {:?}", sql);
                assert!(tokens.iter().any(|t| t.text == "]"), "sql {:?}", sql);
            }
        }
        // Empty brackets stay DuckDB array bounds (`INT[]`/`[]`), not an
        // empty SQLite identifier.
        let tokens =
            tokenize_sql_with_profile("SELECT [] FROM t", &SPEC, DialectProfile::Sqlite).unwrap();
        assert_eq!(tokens[1].text, "[");
        assert_eq!(tokens[1].token_type, TokenType::Operator);
        assert_eq!(tokens[2].text, "]");
        assert_eq!(tokens[2].token_type, TokenType::Operator);
    }
}

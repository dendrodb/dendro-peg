//! Grammar AST and a faithful port of DuckDB v2.0.1's `PEGParser::ParseRules`
//! (`src/parser/peg/peg_parser.cpp`, MIT).  The parser works on raw bytes exactly
//! like the upstream C++ implementation, including line-continuation rules for
//! trailing `/`, the ignored negative lookahead token `!`, and raw literal text
//! (escape sequences are not decoded).

use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Literal(String),
    Reference(String),
    FunctionCall { name: String, arg: Box<Expr> },
    Regex(String),
    Sequence(Vec<Expr>),
    Choice(Vec<Expr>),
    Optional(Box<Expr>),
    /// `+` (one or more)
    Repeat(Box<Expr>),
    /// `*` (zero or more)
    OptionalRepeat(Box<Expr>),
}

impl Expr {
    pub fn children(&self) -> Vec<&Expr> {
        match self {
            Expr::Literal(_) | Expr::Reference(_) | Expr::Regex(_) => Vec::new(),
            Expr::FunctionCall { arg, .. } => vec![arg.as_ref()],
            Expr::Sequence(items) | Expr::Choice(items) => items.iter().collect(),
            Expr::Optional(inner)
            | Expr::Repeat(inner)
            | Expr::OptionalRepeat(inner) => vec![inner.as_ref()],
        }
    }

    pub fn collect_literals(&self, out: &mut Vec<String>) {
        if let Expr::Literal(text) = self {
            out.push(text.clone());
        }
        for child in self.children() {
            child.collect_literals(out);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub name: String,
    /// Parameter names in declaration order (DuckDB supports at most one).
    pub parameters: Vec<String>,
    pub expr: Expr,
}

#[derive(Clone, Debug)]
pub struct Grammar {
    pub rules: Vec<Rule>,
    index: HashMap<String, usize>,
}

impl Grammar {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            index: HashMap::new(),
        }
    }

    pub fn add_rule(&mut self, rule: Rule) -> Result<(), GrammarError> {
        if self.index.contains_key(&rule.name) {
            return Err(GrammarError::new(format!(
                "duplicate rule name '{}'",
                rule.name
            )));
        }
        if rule.parameters.len() > 1 {
            return Err(GrammarError::new(format!(
                "multiple parameters in rule '{}'",
                rule.name
            )));
        }
        let idx = self.rules.len();
        self.index.insert(rule.name.clone(), idx);
        self.rules.push(rule);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Rule> {
        self.index.get(name).map(|&i| &self.rules[i])
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Rule> {
        let idx = *self.index.get(name)?;
        Some(&mut self.rules[idx])
    }

    pub fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    pub fn replace_rule(&mut self, rule: Rule) -> Result<(), GrammarError> {
        let idx = *self
            .index
            .get(&rule.name)
            .ok_or_else(|| GrammarError::new(format!("rule '{}' does not exist", rule.name)))?;
        self.rules[idx] = rule;
        Ok(())
    }
}

impl Default for Grammar {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrammarError {
    pub message: String,
}

impl GrammarError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GrammarError {}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PegToken {
    Literal(String),
    Reference(String),
    Operator(char),
    FunctionCall(String),
    Regex(String),
}

// 三个变体都以 `Rule` 前缀标注其语法角色（rule 名/分隔符/定义）。
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParseState {
    RuleName,
    RuleSeparator,
    RuleDefinition,
}

fn is_newline(c: u8) -> bool {
    c == b'\n' || c == b'\r'
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn is_alnum(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

fn is_peg_operator(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'/' | b'?' | b'*' | b'+' | b'!')
}

struct ExpressionParser {
    tokens: Vec<PegToken>,
    pos: usize,
}

impl ExpressionParser {
    fn has_next(&self) -> bool {
        self.pos < self.tokens.len()
    }

    fn peek(&self) -> &PegToken {
        &self.tokens[self.pos]
    }

    fn advance(&mut self) -> PegToken {
        let token = self.tokens[self.pos].clone();
        self.pos += 1;
        token
    }

    fn is_op(&self, op: char) -> bool {
        self.has_next() && matches!(self.peek(), PegToken::Operator(c) if *c == op)
    }

    fn parse(&mut self) -> Result<Expr, GrammarError> {
        let root = self.parse_choice()?;
        if self.pos != self.tokens.len() {
            return Err(GrammarError::new("Unexpected trailing tokens in PEG rule"));
        }
        Ok(root)
    }

    fn parse_choice(&mut self) -> Result<Expr, GrammarError> {
        let first = self.parse_sequence()?;
        if !self.is_op('/') {
            return Ok(first);
        }
        let mut children = vec![first];
        while self.is_op('/') {
            self.advance();
            children.push(self.parse_sequence()?);
        }
        Ok(Expr::Choice(children))
    }

    fn parse_sequence(&mut self) -> Result<Expr, GrammarError> {
        let mut children = Vec::new();
        while self.has_next() && !self.is_op('/') && !self.is_op(')') {
            children.push(self.parse_postfix()?);
        }
        if children.len() == 1 {
            Ok(children.pop().unwrap())
        } else {
            Ok(Expr::Sequence(children))
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, GrammarError> {
        let node = self.parse_primary()?;
        if self.is_op('?') {
            self.advance();
            return Ok(Expr::Optional(Box::new(node)));
        }
        if self.is_op('*') {
            self.advance();
            return Ok(Expr::OptionalRepeat(Box::new(node)));
        }
        if self.is_op('+') {
            self.advance();
            return Ok(Expr::Repeat(Box::new(node)));
        }
        Ok(node)
    }

    fn parse_primary(&mut self) -> Result<Expr, GrammarError> {
        if self.is_op('(') {
            self.advance();
            let inner = self.parse_choice()?;
            if !self.is_op(')') {
                return Err(GrammarError::new("Expected closing ')' in PEG rule"));
            }
            self.advance();
            return Ok(if matches!(inner, Expr::Sequence(_)) {
                inner
            } else {
                Expr::Sequence(vec![inner])
            });
        }
        if self.is_op('!') {
            // DuckDB v2.0.1 parses and drops negative lookahead (`!X` behaves as `X`).
            self.advance();
            return self.parse_primary();
        }
        if !self.has_next() {
            return Err(GrammarError::new("Unexpected end of PEG rule tokens"));
        }
        match self.advance() {
            PegToken::Literal(text) => Ok(Expr::Literal(text)),
            PegToken::Reference(text) => Ok(Expr::Reference(text)),
            PegToken::FunctionCall(name) => {
                let body = self.parse_choice()?;
                if !self.is_op(')') {
                    return Err(GrammarError::new(format!(
                        "Expected closing ')' after function call '{}'",
                        name
                    )));
                }
                self.advance();
                Ok(Expr::FunctionCall {
                    name,
                    arg: Box::new(body),
                })
            }
            PegToken::Regex(text) => Ok(Expr::Regex(text)),
            PegToken::Operator(c) => Err(GrammarError::new(format!(
                "unrecognized peg token type (operator '{}')",
                c
            ))),
        }
    }
}

fn build_expression(tokens: &[PegToken]) -> Result<Expr, GrammarError> {
    let mut parser = ExpressionParser {
        tokens: tokens.to_vec(),
        pos: 0,
    };
    parser.parse()
}

/// Port of `PEGParser::ParseRules` from DuckDB v2.0.1.
pub fn parse_peg_rules(contents: &str) -> Result<Vec<Rule>, GrammarError> {
    let bytes = contents.as_bytes();
    let len = bytes.len();
    let mut rules: Vec<Rule> = Vec::new();

    let mut rule_name = String::new();
    let mut parse_state = ParseState::RuleName;
    let mut bracket_count: usize = 0;
    let mut tokens: Vec<PegToken> = Vec::new();
    let mut parameters: Vec<String> = Vec::new();
    let mut in_or_clause = false;
    let mut c: usize = 0;

    let add_rule = |rules: &mut Vec<Rule>, name: String, params: Vec<String>, expr: Expr| -> Result<(), GrammarError> {
        if rules.iter().any(|r| r.name == name) {
            return Err(GrammarError::new(format!(
                "Failed to parse grammar - duplicate rule name {}",
                name
            )));
        }
        rules.push(Rule {
            name,
            parameters: params,
            expr,
        });
        Ok(())
    };

    while c < len {
        let ch = bytes[c];
        if ch == b'#' {
            while c < len && !is_newline(bytes[c]) {
                c += 1;
            }
            continue;
        }
        if parse_state == ParseState::RuleDefinition
            && is_newline(ch)
            && bracket_count == 0
            && !in_or_clause
            && !tokens.is_empty()
        {
            let expr = build_expression(&tokens)?;
            tokens.clear();
            let params = std::mem::take(&mut parameters);
            let name = std::mem::take(&mut rule_name);
            add_rule(&mut rules, name, params, expr)?;
            parse_state = ParseState::RuleName;
            c += 1;
            continue;
        }
        if is_space(ch) {
            c += 1;
            continue;
        }
        match parse_state {
            ParseState::RuleName => {
                let start_pos = c;
                if bytes[c] == b'%' {
                    c += 1;
                }
                while c < len && is_alnum(bytes[c]) {
                    c += 1;
                }
                if c == start_pos {
                    return Err(GrammarError::new(format!(
                        "Failed to parse grammar - expected an alpha-numeric rule name (pos {})",
                        c
                    )));
                }
                rule_name = contents[start_pos..c].to_string();
                tokens.clear();
                parameters.clear();
                parse_state = ParseState::RuleSeparator;
            }
            ParseState::RuleSeparator => {
                if bytes[c] == b'(' {
                    if !parameters.is_empty() {
                        return Err(GrammarError::new(format!(
                            "Failed to parse grammar - multiple parameters at position {}",
                            c
                        )));
                    }
                    c += 1;
                    let parameter_start = c;
                    while c < len && is_alnum(bytes[c]) {
                        c += 1;
                    }
                    if parameter_start == c {
                        return Err(GrammarError::new(format!(
                            "Failed to parse grammar - expected a parameter at position {}",
                            c
                        )));
                    }
                    parameters.push(contents[parameter_start..c].to_string());
                    if c >= len || bytes[c] != b')' {
                        return Err(GrammarError::new(format!(
                            "Failed to parse grammar - expected closing bracket at position {}",
                            c
                        )));
                    }
                    c += 1;
                } else {
                    if c + 1 >= len || bytes[c] != b'<' || bytes[c + 1] != b'-' {
                        return Err(GrammarError::new(format!(
                            "Failed to parse grammar - expected a rule definition (<-) (pos {})",
                            c
                        )));
                    }
                    c += 2;
                    parse_state = ParseState::RuleDefinition;
                }
            }
            ParseState::RuleDefinition => {
                in_or_clause = false;
                if bytes[c] == b'\'' {
                    c += 1;
                    let literal_start = c;
                    while c < len && bytes[c] != b'\'' {
                        if bytes[c] == b'\\' {
                            c += 1;
                        }
                        c += 1;
                    }
                    if c >= len {
                        return Err(GrammarError::new(
                            "Failed to parse grammar - did not find closing '",
                        ));
                    }
                    tokens.push(PegToken::Literal(
                        contents[literal_start..c].to_string(),
                    ));
                    c += 1;
                    if c < len && bytes[c] == b'i' {
                        return Err(GrammarError::new(format!(
                            "Failed to parse grammar - unexpected \"i\" found in grammar near rule {}",
                            rule_name
                        )));
                    }
                } else if c < len && is_alnum(bytes[c]) {
                    let rule_start = c;
                    while c < len && is_alnum(bytes[c]) {
                        c += 1;
                    }
                    let text = contents[rule_start..c].to_string();
                    if c < len && bytes[c] == b'(' {
                        c += 1;
                        bracket_count += 1;
                        tokens.push(PegToken::FunctionCall(text));
                    } else {
                        tokens.push(PegToken::Reference(text));
                    }
                } else if c < len && (bytes[c] == b'[' || bytes[c] == b'<') {
                    let rule_start = c;
                    let final_char = if bytes[c] == b'[' { b']' } else { b'>' };
                    while c < len && bytes[c] != final_char {
                        if bytes[c] == b'\\' {
                            c += 1;
                        }
                        if c < len {
                            c += 1;
                        }
                    }
                    if c >= len {
                        return Err(GrammarError::new(
                            "Failed to parse grammar - unterminated regular expression",
                        ));
                    }
                    c += 1;
                    tokens.push(PegToken::Regex(
                        contents[rule_start..c].to_string(),
                    ));
                } else if is_peg_operator(bytes[c]) {
                    let op = bytes[c];
                    if op == b'(' {
                        bracket_count += 1;
                    } else if op == b')' {
                        if bracket_count == 0 {
                            return Err(GrammarError::new(format!(
                                "Failed to parse grammar - unclosed bracket at position {} in rule {}",
                                c, rule_name
                            )));
                        }
                        bracket_count -= 1;
                    } else if op == b'/' {
                        in_or_clause = true;
                    }
                    tokens.push(PegToken::Operator(op as char));
                    c += 1;
                } else {
                    return Err(GrammarError::new(format!(
                        "Unrecognized rule contents in rule {} (character {})",
                        rule_name,
                        bytes[c] as char
                    )));
                }
            }
        }
    }

    if parse_state == ParseState::RuleSeparator {
        return Err(GrammarError::new(format!(
            "Failed to parse grammar - rule {} does not have a definition",
            rule_name
        )));
    }
    if parse_state == ParseState::RuleDefinition {
        if tokens.is_empty() {
            return Err(GrammarError::new(format!(
                "Failed to parse grammar - rule {} is empty",
                rule_name
            )));
        }
        let expr = build_expression(&tokens)?;
        add_rule(&mut rules, rule_name, parameters, expr)?;
    }
    Ok(rules)
}

/// Parses a single rule definition (used by overlays/tests).  Returns an error
/// unless the text contains exactly one rule.
pub fn parse_single_rule(definition: &str) -> Result<Rule, GrammarError> {
    let mut rules = parse_peg_rules(definition)?;
    if rules.len() != 1 {
        return Err(GrammarError::new("Expected exactly one PEG rule definition"));
    }
    Ok(rules.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_sequence_and_choice() {
        let rules = parse_peg_grammar_for_test("A <- 'X' B? / (C D)*");
        assert_eq!(rules.len(), 1);
        let expr = &rules[0].expr;
        match expr {
            Expr::Choice(parts) => {
                assert_eq!(parts.len(), 2);
                match &parts[0] {
                    Expr::Sequence(seq) => {
                        assert_eq!(seq.len(), 2);
                        assert_eq!(seq[0], Expr::Literal("X".into()));
                        assert!(matches!(seq[1], Expr::Optional(_)));
                    }
                    other => panic!("unexpected {:?}", other),
                }
                match &parts[1] {
                    Expr::OptionalRepeat(inner) => {
                        assert!(matches!(inner.as_ref(), Expr::Sequence(_)));
                    }
                    other => panic!("unexpected {:?}", other),
                }
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn line_continuation_requires_trailing_slash() {
        let rules = parse_peg_grammar_for_test("A <- 'X' /\n 'Y'\nB <- A");
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].name, "A");
        assert_eq!(rules[1].name, "B");
    }

    #[test]
    fn negative_lookahead_is_dropped_like_duckdb() {
        let rules = parse_peg_grammar_for_test("A <- !B C");
        match &rules[0].expr {
            Expr::Sequence(seq) => {
                assert_eq!(seq.len(), 2);
                assert_eq!(seq[0], Expr::Reference("B".into()));
                assert_eq!(seq[1], Expr::Reference("C".into()));
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn rejects_unexpected_i_after_literal() {
        let err = parse_peg_rules("A <- 'x'i").unwrap_err();
        assert!(err.message.contains("unexpected \"i\""));
    }

    #[test]
    fn rejects_duplicate_rule() {
        let err = parse_peg_rules("A <- 'x'\nA <- 'y'\n").unwrap_err();
        assert!(err.message.contains("duplicate rule name"));
    }

    fn parse_peg_grammar_for_test(text: &str) -> Vec<Rule> {
        parse_peg_rules(text).unwrap()
    }
}

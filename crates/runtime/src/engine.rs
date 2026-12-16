//! PEG parse engine entry point and parse-tree helpers.

use crate::checks::validate_semantics_with_profile;
use crate::matchers::MatchState;
use crate::normalize::normalize_sql_bytes;
use crate::tokenizer::tokenize_sql_with_profile;
use crate::types::{
    DialectProfile, GrammarSpec, Node, NodeId, NodeKind, ParseOutcome, ParseTree, RootMatcher,
    Token,
};
use std::collections::HashSet;

fn collect_rules_dfs(
    nodes: &[Node],
    node: NodeId,
    rule_id: u32,
    visited: &mut HashSet<NodeId>,
    out: &mut Vec<NodeId>,
) {
    if !visited.insert(node) {
        return;
    }
    let n = &nodes[node];
    if n.kind == NodeKind::Rule && n.rule_id == rule_id {
        out.push(node);
    }
    for &child in &n.children {
        collect_rules_dfs(nodes, child, rule_id, visited, out);
    }
}

/// Runs normalization + tokenization + the generated grammar matcher +
/// parser-stage semantic validation, byte-for-byte equivalent to the C++
/// runtime's `parse`.
pub fn parse(
    spec: &GrammarSpec,
    sql: &str,
    root: RootMatcher,
    grammar_name: &str,
) -> ParseOutcome {
    parse_with_profile(spec, sql, root, grammar_name, DialectProfile::DuckDb)
}

/// Profile-aware variant of [`parse`].
pub fn parse_with_profile(
    spec: &GrammarSpec,
    sql: &str,
    root: RootMatcher,
    grammar_name: &str,
    profile: DialectProfile,
) -> ParseOutcome {
    parse_bytes_with_profile(spec, sql.as_bytes(), root, grammar_name, profile)
}

/// Byte-oriented variant of [`parse`]; handles invalid UTF-8 identically to
/// the C++ runtime instead of rejecting before validation.
pub fn parse_bytes(
    spec: &GrammarSpec,
    sql: &[u8],
    root: RootMatcher,
    grammar_name: &str,
) -> ParseOutcome {
    parse_bytes_with_profile(spec, sql, root, grammar_name, DialectProfile::DuckDb)
}

/// Profile-aware byte-oriented parser entry point.
pub fn parse_bytes_with_profile(
    spec: &GrammarSpec,
    sql: &[u8],
    root: RootMatcher,
    grammar_name: &str,
    profile: DialectProfile,
) -> ParseOutcome {
    match parse_tree_inner(spec, sql, root, grammar_name, profile) {
        Ok(_) => ParseOutcome::accepted(),
        Err(outcome) => outcome,
    }
}

/// Default-profile full-tree variant (DuckDB CLI-parity profile).
pub fn parse_tree_bytes(
    spec: &GrammarSpec,
    sql: &[u8],
    root: RootMatcher,
    grammar_name: &str,
) -> Result<ParseTree, ParseOutcome> {
    parse_tree_bytes_with_profile(spec, sql, root, grammar_name, DialectProfile::DuckDb)
}

/// Full-tree variant of [`parse_bytes_with_profile`]: returns the normalized
/// SQL, token stream and PEG node pool on success (same acceptance/error
/// semantics as `parse_bytes_with_profile`).
pub fn parse_tree_bytes_with_profile(
    spec: &GrammarSpec,
    sql: &[u8],
    root: RootMatcher,
    grammar_name: &str,
    profile: DialectProfile,
) -> Result<ParseTree, ParseOutcome> {
    parse_tree_inner(spec, sql, root, grammar_name, profile)
}

fn parse_tree_inner(
    spec: &GrammarSpec,
    sql: &[u8],
    root: RootMatcher,
    grammar_name: &str,
    profile: DialectProfile,
) -> Result<ParseTree, ParseOutcome> {
    let _ = grammar_name;
    let normalized = match normalize_sql_bytes(sql) {
        Ok(normalized) => normalized,
        Err(e) => return Err(ParseOutcome::rejected(e.message, e.syntax_error, Some(e.offset))),
    };
    let normalized_str = match String::from_utf8(normalized) {
        Ok(text) => text,
        Err(e) => {
            return Err(ParseOutcome::rejected(
                "Invalid UTF-8 in query (invalid unicode)",
                false,
                Some(e.utf8_error().valid_up_to()),
            ));
        }
    };
    let tokens = match tokenize_sql_with_profile(&normalized_str, spec, profile) {
        Ok(tokens) => tokens,
        Err(e) => return Err(ParseOutcome::rejected(e.message, e.syntax_error, Some(e.offset))),
    };
    let mut state = MatchState::new_with_profile(spec, &tokens, profile);
    let root_result = root(&mut state);
    let root_node = match root_result {
        Ok(node) => node,
        Err(e) => return Err(ParseOutcome::rejected(e.message, e.syntax_error, Some(e.offset))),
    };
    let root_node = match root_node {
        Some(node) => node,
        None => {
            let offset = tokens
                .get(state.furthest)
                .map(|t| t.offset)
                .unwrap_or(normalized_str.len());
            return Err(ParseOutcome::rejected("syntax error", true, Some(offset)));
        }
    };
    if state.pos != tokens.len() {
        let offset = tokens
            .get(state.pos)
            .map(|t| t.offset)
            .unwrap_or(normalized_str.len());
        return Err(ParseOutcome::rejected("syntax error", true, Some(offset)));
    }
    let mut semantic_error = String::new();
    if !validate_semantics_with_profile(
        spec,
        &tokens,
        &state.pool,
        root_node,
        &mut semantic_error,
        profile,
    ) {
        return Err(ParseOutcome::rejected(semantic_error, true, None));
    }
    let nodes = state.pool;
    Ok(ParseTree {
        normalized_sql: normalized_str,
        tokens,
        nodes,
        root: root_node,
    })
}

pub fn node_first_token<'a>(
    nodes: &[Node],
    node: Option<NodeId>,
    tokens: &'a [Token],
) -> Option<&'a Token> {
    let node = node?;
    let n = &nodes[node];
    if n.begin_tok >= tokens.len() {
        return None;
    }
    tokens.get(n.begin_tok)
}

pub fn node_text_span(nodes: &[Node], node: Option<NodeId>, tokens: &[Token]) -> String {
    let Some(node) = node else {
        return String::new();
    };
    let n = &nodes[node];
    let mut out = String::new();
    let begin = n.begin_tok;
    let end = n.end_tok.min(tokens.len());
    if begin >= end {
        return out;
    }
    for (i, token) in tokens[begin..end].iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&token.text);
    }
    out
}

pub fn collect_rule_nodes(nodes: &[Node], node: NodeId, rule_id: u32) -> Vec<NodeId> {
    let mut result = Vec::new();
    let mut visited = HashSet::new();
    collect_rules_dfs(nodes, node, rule_id, &mut visited, &mut result);
    result
}

pub fn find_first_rule(nodes: &[Node], node: NodeId, rule_id: u32) -> Option<NodeId> {
    collect_rule_nodes(nodes, node, rule_id).first().copied()
}

pub fn find_rule_id(spec: &GrammarSpec, name: &str) -> Option<u32> {
    spec.rule_names
        .iter()
        .position(|&rule_name| rule_name == name)
        .map(|i| i as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{AtomKind, LiteralEntry, Node, NodeKind, ParseError, SuggestionState};

    static LITERALS: [LiteralEntry; 1] = [LiteralEntry {
        text: "select",
        id: 1,
        flags: 0,
    }];
    static RULE_NAMES: [&str; 0] = [];
    static SPEC: GrammarSpec = GrammarSpec {
        literals: &LITERALS,
        max_literal_length: 6,
        rule_names: &RULE_NAMES,
    };

    fn trivial_root(s: &mut MatchState<'_>) -> Result<Option<NodeId>, ParseError> {
        let start = s.pos;
        let Some(lit) = s.match_literal(1)? else {
            return Ok(None);
        };
        let Some(eof) = s.match_end_of_input()? else {
            s.pos = start;
            return Ok(None);
        };
        let seq = s.make_sequence(&[lit, eof]);
        Ok(Some(s.make_rule(0, seq, start, s.pos)))
    }

    #[test]
    fn parse_accepts_and_rejects_with_offsets() {
        let ok = parse(&SPEC, "SELECT", trivial_root, "test");
        assert!(ok.accepted, "{:?}", ok);
        assert_eq!(ok.offset, None);
        let bad = parse(&SPEC, "SELECT 1", trivial_root, "test");
        assert!(!bad.accepted);
        assert_eq!(bad.message, "syntax error");
        assert_eq!(bad.offset, Some(7));
        let bad = parse_bytes(&SPEC, b"SELECT\xff", trivial_root, "test");
        assert!(!bad.accepted);
        assert_eq!(bad.offset, Some(6));
        assert!(bad.message.contains("byte sequence mismatch"));
    }

    #[test]
    fn parse_tree_helpers() {
        let mut nodes: Vec<Node> = Vec::new();
        // rule 0 -> sequence -> literal atom
        let lit = 0;
        nodes.push(Node::new(NodeKind::Atom, 0, AtomKind::Literal as u32, 0, 1, vec![]));
        let seq = 1;
        nodes.push(Node::new(NodeKind::Sequence, 0, 0, 0, 1, vec![lit]));
        let rule = 2;
        nodes.push(Node::new(NodeKind::Rule, 0, 0, 0, 1, vec![seq]));
        assert_eq!(collect_rule_nodes(&nodes, rule, 0), vec![rule]);
        assert_eq!(find_first_rule(&nodes, rule, 0), Some(rule));
    }

    #[test]
    fn identifier_mask_suggestion_smoke() {
        // Ensure public SuggestionState is usable from engine tests too.
        let _ = SuggestionState::Variable;
    }
}

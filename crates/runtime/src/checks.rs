#![allow(non_snake_case)]
//! Parser-stage semantic validations mirroring DuckDB v2.0.1 PEGTransformer
//! ParserExceptions that are observable as "Parser Error" in the CLI.
//!
//! These run only after the generated PEG grammar matcher accepted the token
//! stream.  This is a faithful port of `runtime/src/checks.cpp` (and therefore
//! of the specific checks DuckDB's PEGTransformer performs while transforming
//! the parse tree: ColumnDefinition type check, INSERT ON CONFLICT/DEFAULT
//! VALUES conflicts, FK actions, duplicate CTE names, parameter numbering,
//! DISTINCT/ALL arguments, qualified UPDATE SET targets, SELECT target list,
//! window definitions/references/in-window checks and frame clause validation,
//! and CLI shell ExpressionStatement checks).
//!
//! DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

use crate::engine::collect_rule_nodes;
use crate::types::{profile_config, DialectProfile, GrammarSpec, Node, NodeId, NodeKind, Token};
use std::collections::{BTreeSet, HashMap, HashSet};

const NONE: u32 = u32::MAX;

#[inline]
fn ascii_lower(c: u8) -> u8 {
    if c.is_ascii_uppercase() {
        c + (b'a' - b'A')
    } else {
        c
    }
}

fn lower_ascii(s: &str) -> String {
    let mut bytes = s.as_bytes().to_vec();
    for b in &mut bytes {
        *b = ascii_lower(*b);
    }
    String::from_utf8(bytes).expect("lower_ascii input must be valid UTF-8")
}

fn rule_body(nodes: &[Node], rule: NodeId) -> Option<NodeId> {
    let node = &nodes[rule];
    if node.kind != NodeKind::Rule || node.children.is_empty() {
        return None;
    }
    Some(node.children[0])
}

/// Returns the direct elements of a rule whose body is a sequence; if the body
/// is a single expression it is returned as a one-element list.
fn rule_body_elements(nodes: &[Node], rule: NodeId) -> Vec<NodeId> {
    let Some(body) = rule_body(nodes, rule) else {
        return Vec::new();
    };
    if nodes[body].kind == NodeKind::Sequence {
        return nodes[body].children.clone();
    }
    vec![body]
}

fn optional_inner(nodes: &[Node], node: NodeId) -> Option<NodeId> {
    let n = &nodes[node];
    if n.kind == NodeKind::Optional {
        n.children.first().copied()
    } else {
        None
    }
}

fn unwrap_optional(nodes: &[Node], node: NodeId) -> Option<NodeId> {
    let n = &nodes[node];
    if n.kind == NodeKind::Optional {
        n.children.first().copied()
    } else {
        Some(node)
    }
}

fn is_rule(nodes: &[Node], node: Option<NodeId>, rule_id: u32) -> bool {
    match node {
        Some(n) => nodes[n].kind == NodeKind::Rule && nodes[n].rule_id == rule_id,
        None => false,
    }
}

fn normalize_identifier_text(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8>;
    if bytes.len() >= 2 && bytes[0] == b'[' && bytes[bytes.len() - 1] == b']' {
        out = bytes[1..bytes.len() - 1].to_vec();
    } else if bytes.len() >= 2 {
        let q = bytes[0];
        if (q == b'"' || q == b'`' || q == b'\'') && bytes[bytes.len() - 1] == q {
            let inner = &bytes[1..bytes.len() - 1];
            out = Vec::with_capacity(inner.len());
            let mut i = 0usize;
            while i < inner.len() {
                if inner[i] == q && i + 1 < inner.len() && inner[i + 1] == q {
                    out.push(q);
                    i += 2;
                } else {
                    out.push(inner[i]);
                    i += 1;
                }
            }
        } else {
            out = bytes.to_vec();
        }
    } else {
        out = bytes.to_vec();
    }
    for b in &mut out {
        *b = ascii_lower(*b);
    }
    String::from_utf8(out).expect("identifier text must stay valid UTF-8")
}

fn first_text_of_node<'a>(
    nodes: &[Node],
    node: Option<NodeId>,
    tokens: &'a [Token],
) -> &'a str {
    let node = match node {
        Some(node) => node,
        None => return "",
    };
    let n = &nodes[node];
    if n.begin_tok >= tokens.len() {
        return "";
    }
    &tokens[n.begin_tok].text
}

/// Normalize the identifier represented by a rule node.  For rules whose span
/// includes punctuation (ParensIdentifier) find the inner Identifier rule first.
fn identifier_from_node(
    nodes: &[Node],
    node: Option<NodeId>,
    tokens: &[Token],
    id_identifier: u32,
) -> String {
    let Some(node) = node else {
        return String::new();
    };
    let id_node = if is_rule(nodes, Some(node), id_identifier) {
        Some(node)
    } else {
        collect_rule_nodes(nodes, node, id_identifier)
            .into_iter()
            .next()
    };
    if let Some(id_node) = id_node {
        let n = &nodes[id_node];
        if n.begin_tok < tokens.len() {
            return normalize_identifier_text(&tokens[n.begin_tok].text);
        }
    }
    let n = &nodes[node];
    if n.begin_tok < tokens.len() {
        return normalize_identifier_text(&tokens[n.begin_tok].text);
    }
    String::new()
}

#[allow(dead_code)]
fn body_child_text(rule: NodeId, index: usize, nodes: &[Node], tokens: &[Token]) -> String {
    let elements = rule_body_elements(nodes, rule);
    if index >= elements.len() {
        return String::new();
    }
    first_text_of_node(nodes, Some(elements[index]), tokens).to_string()
}

fn parse_parameter_number(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    let mut has_digit = false;
    let mut prev_digit = false;
    let mut acc: u64 = 0;
    for &c in text.as_bytes() {
        if c.is_ascii_digit() {
            let digit = (c - b'0') as u64;
            if acc > ((i64::MAX as u64) - digit) / 10 {
                return None;
            }
            acc = acc * 10 + digit;
            has_digit = true;
            prev_digit = true;
        } else if c == b'_' && prev_digit {
            prev_digit = false;
        } else {
            return None;
        }
    }
    if !has_digit || !prev_digit {
        return None;
    }
    Some(acc as i64)
}

#[allow(dead_code)]
struct Checker<'a> {
    spec: &'a GrammarSpec,
    profile: DialectProfile,
    tokens: &'a [Token],
    nodes: &'a [Node],
    error: String,

    id_ColumnDefinition: u32,
    id_Type: u32,
    id_GeneratedColumn: u32,
    id_InsertStatement: u32,
    id_OrAction: u32,
    id_OnConflictClause: u32,
    id_InsertColumnList: u32,
    id_OverridingClause: u32,
    id_InsertValues: u32,
    id_DefaultValues: u32,
    id_CascadeKeyAction: u32,
    id_SetNullKeyAction: u32,
    id_SetDefaultKeyAction: u32,
    id_WithClause: u32,
    id_WithStatement: u32,
    id_ColIdOrString: u32,
    id_QuestionMarkNumberedParameter: u32,
    id_NumberedParameter: u32,
    id_FunctionExpressionArgumentList: u32,
    id_FunctionArgumentList: u32,
    id_DistinctOrAll: u32,
    id_DistinctKeyword: u32,
    id_AllKeyword: u32,
    id_UpdateSetColumnTarget: u32,
    id_DotIdentifier: u32,
    id_SimpleSelect: u32,
    id_WindowClause: u32,
    id_WindowDefinition: u32,
    id_WindowFrameDefinition: u32,
    id_OverClause: u32,
    id_IdentifierWindowFrame: u32,
    id_ParensIdentifier: u32,
    id_BaseWindowName: u32,
    id_WindowFrameContents: u32,
    id_WindowPartition: u32,
    id_OrderByClause: u32,
    id_FrameClause: u32,
    id_Framing: u32,
    id_FrameExtent: u32,
    id_BetweenFrameExtent: u32,
    id_SingleFrameExtent: u32,
    id_FrameBound: u32,
    id_FrameUnbounded: u32,
    id_FrameCurrentRow: u32,
    id_FrameExpression: u32,
    id_WindowFrameNameContents: u32,
    id_WindowFrameNameContentsParens: u32,
    id_WindowFrameContentsParens: u32,
    id_Identifier: u32,
    id_SelectClause: u32,
    id_TargetList: u32,
    id_DistinctClause: u32,
    id_ExpressionStatement: u32,
    id_ExpressionAlias: u32,
    id_ColIdExpression: u32,
    id_ExpressionAsCollabel: u32,
    id_Expression: u32,
    id_ColumnReference: u32,
    colref_whitelist_ids: HashSet<u32>,

    seen_inside_window: HashSet<NodeId>,
    seen_outside_window: HashSet<NodeId>,
    seen_scoped: HashSet<(NodeId, i32)>,
    next_scope_id: i32,
}

#[derive(Clone, Copy, Debug, Default)]
struct WindowInfo {
    has_order_by: bool,
    has_partition_by: bool,
    frame_nondefault: bool,
}

struct WindowScope {
    windows: HashMap<String, WindowInfo>,
    id: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameBoundary {
    UnboundedPreceding,
    UnboundedFollowing,
    CurrentRowRange,
    ExprPrecedingRange,
    ExprFollowingRange,
    Invalid,
}

impl Default for FrameBoundary {
    fn default() -> Self {
        FrameBoundary::Invalid
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct ParsedBound {
    boundary: FrameBoundary,
    has_expr: bool,
}

impl<'a> Checker<'a> {
    fn new(
        spec: &'a GrammarSpec,
        tokens: &'a [Token],
        nodes: &'a [Node],
        profile: DialectProfile,
    ) -> Self {
        let mut by_name: HashMap<&str, u32> = HashMap::with_capacity(spec.rule_names.len());
        for (i, &name) in spec.rule_names.iter().enumerate() {
            by_name.insert(name, i as u32);
        }
        let id = |name: &str| -> u32 { *by_name.get(name).unwrap_or(&NONE) };
        let mut colref_whitelist_ids = HashSet::new();
        for name in [
            "Expression",
            "LogicalOrExpression",
            "LogicalAndExpression",
            "LogicalNotExpression",
            "IsExpression",
            "IsDistinctFromExpression",
            "ComparisonExpression",
            "BetweenInLikeExpression",
            "OtherOperatorExpression",
            "InfixOtherOperatorExpression",
            "BitwiseExpression",
            "TildeExpression",
            "AdditiveExpression",
            "MultiplicativeExpression",
            "ExponentiationExpression",
            "CollateExpression",
            "AtTimeZoneExpression",
            "UnaryExpression",
            "PrefixExpression",
            "BaseExpression",
            "SingleExpression",
            "ParensExpression",
        ] {
            let rule_id = id(name);
            if rule_id != NONE {
                colref_whitelist_ids.insert(rule_id);
            }
        }
        Self {
            spec,
            profile,
            tokens,
            nodes,
            error: String::new(),
            id_ColumnDefinition: id("ColumnDefinition"),
            id_Type: id("Type"),
            id_GeneratedColumn: id("GeneratedColumn"),
            id_InsertStatement: id("InsertStatement"),
            id_OrAction: id("OrAction"),
            id_OnConflictClause: id("OnConflictClause"),
            id_InsertColumnList: id("InsertColumnList"),
            id_OverridingClause: id("OverridingClause"),
            id_InsertValues: id("InsertValues"),
            id_DefaultValues: id("DefaultValues"),
            id_CascadeKeyAction: id("CascadeKeyAction"),
            id_SetNullKeyAction: id("SetNullKeyAction"),
            id_SetDefaultKeyAction: id("SetDefaultKeyAction"),
            id_WithClause: id("WithClause"),
            id_WithStatement: id("WithStatement"),
            id_ColIdOrString: id("ColIdOrString"),
            id_QuestionMarkNumberedParameter: id("QuestionMarkNumberedParameter"),
            id_NumberedParameter: id("NumberedParameter"),
            id_FunctionExpressionArgumentList: id("FunctionExpressionArgumentList"),
            id_FunctionArgumentList: id("FunctionArgumentList"),
            id_DistinctOrAll: id("DistinctOrAll"),
            id_DistinctKeyword: id("DistinctKeyword"),
            id_AllKeyword: id("AllKeyword"),
            id_UpdateSetColumnTarget: id("UpdateSetColumnTarget"),
            id_DotIdentifier: id("DotIdentifier"),
            id_SimpleSelect: id("SimpleSelect"),
            id_WindowClause: id("WindowClause"),
            id_WindowDefinition: id("WindowDefinition"),
            id_WindowFrameDefinition: id("WindowFrameDefinition"),
            id_OverClause: id("OverClause"),
            id_IdentifierWindowFrame: id("IdentifierWindowFrame"),
            id_ParensIdentifier: id("ParensIdentifier"),
            id_BaseWindowName: id("BaseWindowName"),
            id_WindowFrameContents: id("WindowFrameContents"),
            id_WindowPartition: id("WindowPartition"),
            id_OrderByClause: id("OrderByClause"),
            id_FrameClause: id("FrameClause"),
            id_Framing: id("Framing"),
            id_FrameExtent: id("FrameExtent"),
            id_BetweenFrameExtent: id("BetweenFrameExtent"),
            id_SingleFrameExtent: id("SingleFrameExtent"),
            id_FrameBound: id("FrameBound"),
            id_FrameUnbounded: id("FrameUnbounded"),
            id_FrameCurrentRow: id("FrameCurrentRow"),
            id_FrameExpression: id("FrameExpression"),
            id_WindowFrameNameContents: id("WindowFrameNameContents"),
            id_WindowFrameNameContentsParens: id("WindowFrameNameContentsParens"),
            id_WindowFrameContentsParens: id("WindowFrameContentsParens"),
            id_Identifier: id("Identifier"),
            id_SelectClause: id("SelectClause"),
            id_TargetList: id("TargetList"),
            id_DistinctClause: id("DistinctClause"),
            id_ExpressionStatement: id("ExpressionStatement"),
            id_ExpressionAlias: id("ExpressionAlias"),
            id_ColIdExpression: id("ColIdExpression"),
            id_ExpressionAsCollabel: id("ExpressionAsCollabel"),
            id_Expression: id("Expression"),
            id_ColumnReference: id("ColumnReference"),
            colref_whitelist_ids,
            seen_inside_window: HashSet::new(),
            seen_outside_window: HashSet::new(),
            seen_scoped: HashSet::new(),
            next_scope_id: 1,
        }
    }

    fn has_id(&self, id: u32) -> bool {
        id != NONE
    }

    fn reject<S: Into<String>>(&mut self, message: S) -> bool {
        self.error = message.into();
        false
    }

    fn node(&self, id: NodeId) -> &'a Node {
        &self.nodes[id]
    }

    // ------------------------------------------------------------------
    // Generic global checks (plus window-in-window ancestor check)
    // ------------------------------------------------------------------
    fn walk_global(&mut self, node: NodeId, inside_window_definition: bool) -> bool {
        if inside_window_definition {
            if !self.seen_inside_window.insert(node) {
                return true;
            }
        } else if !self.seen_outside_window.insert(node) {
            return true;
        }
        let kind = self.node(node).kind;
        let rule_id = self.node(node).rule_id;
        if kind == NodeKind::Rule {
            let id = rule_id;
            if id == self.id_ColumnDefinition && self.has_id(id) {
                if self.profile != DialectProfile::Sqlite
                    && !self.check_column_definition(node)
                {
                    return false;
                }
            } else if id == self.id_InsertStatement && self.has_id(id) {
                if !self.check_insert_statement(node) {
                    return false;
                }
            } else if self.has_id(id)
                && (id == self.id_CascadeKeyAction
                    || id == self.id_SetNullKeyAction
                    || id == self.id_SetDefaultKeyAction)
                && self.profile != DialectProfile::Sqlite
            {
                return self.reject(
                    "FOREIGN KEY constraints cannot use CASCADE, SET NULL or SET DEFAULT",
                );
            } else if id == self.id_UpdateSetColumnTarget && self.has_id(id) {
                if !self.check_update_set_target(node) {
                    return false;
                }
            } else if self.has_id(id)
                && (id == self.id_QuestionMarkNumberedParameter
                    || id == self.id_NumberedParameter)
            {
                if !self.check_numbered_parameter(node) {
                    return false;
                }
            } else if id == self.id_FunctionExpressionArgumentList && self.has_id(id) {
                if !self.check_function_argument_list(node) {
                    return false;
                }
            } else if id == self.id_WithClause && self.has_id(id) {
                if !self.check_with_clause(node) {
                    return false;
                }
            } else if id == self.id_SelectClause && self.has_id(id) {
                if !self.check_select_clause(node) {
                    return false;
                }
            } else if id == self.id_ExpressionStatement && self.has_id(id) {
                if !self.check_expression_statement(node) {
                    return false;
                }
            } else if id == self.id_OverClause
                && self.has_id(id)
                && inside_window_definition
                && self.profile != DialectProfile::Sqlite
            {
                return self.reject("window functions are not allowed in window definitions");
            }
        }
        let child_inside = inside_window_definition
            || (kind == NodeKind::Rule
                && rule_id == self.id_WindowFrameDefinition
                && self.has_id(self.id_WindowFrameDefinition));
        let child_count = self.node(node).children.len();
        for i in 0..child_count {
            let child = self.node(node).children[i];
            if !self.walk_global(child, child_inside) {
                return false;
            }
        }
        true
    }

    fn check_column_definition(&mut self, node: NodeId) -> bool {
        let elements = rule_body_elements(self.nodes, node);
        let mut has_type = false;
        let mut has_generated = false;
        for &element in &elements {
            let Some(inner) = optional_inner(self.nodes, element) else {
                continue;
            };
            if is_rule(self.nodes, Some(inner), self.id_Type) && self.has_id(self.id_Type) {
                has_type = true;
            }
            if is_rule(self.nodes, Some(inner), self.id_GeneratedColumn)
                && self.has_id(self.id_GeneratedColumn)
            {
                has_generated = true;
            }
        }
        if !has_type && !has_generated {
            let name = if !elements.is_empty() {
                first_text_of_node(self.nodes, Some(elements[0]), self.tokens).to_string()
            } else {
                String::new()
            };
            return self.reject(format!(
                "Column {} must have a type or be defined as a GENERATED column.",
                name
            ));
        }
        true
    }

    fn optional_direct_rule(&self, elements: &[NodeId], rule_id: u32) -> Option<NodeId> {
        if !self.has_id(rule_id) {
            return None;
        }
        for &element in elements {
            let inner = optional_inner(self.nodes, element);
            if is_rule(self.nodes, inner, rule_id) {
                return inner;
            }
        }
        None
    }

    fn direct_rule(&self, elements: &[NodeId], rule_id: u32) -> Option<NodeId> {
        if !self.has_id(rule_id) {
            return None;
        }
        for &element in elements {
            if is_rule(self.nodes, Some(element), rule_id) {
                return Some(element);
            }
        }
        None
    }

    fn check_insert_statement(&mut self, node: NodeId) -> bool {
        let elements = rule_body_elements(self.nodes, node);
        let or_action = self.optional_direct_rule(&elements, self.id_OrAction);
        let on_conflict = self.optional_direct_rule(&elements, self.id_OnConflictClause);
        if self.profile != DialectProfile::Sqlite
            && or_action.is_some()
            && on_conflict.is_some()
        {
            return self.reject(
                "You can not provide both OR REPLACE|IGNORE and an ON CONFLICT clause, please remove the first if you want to have more granular control",
            );
        }
        let insert_values = self.direct_rule(&elements, self.id_InsertValues);
        let mut default_values = false;
        if let Some(insert_values) = insert_values {
            if self.has_id(self.id_DefaultValues) {
                let found = collect_rule_nodes(self.nodes, insert_values, self.id_DefaultValues);
                default_values = !found.is_empty();
            }
        }
        if default_values {
            let column_list = self.optional_direct_rule(&elements, self.id_InsertColumnList);
            if column_list.is_some() {
                return self.reject(
                    "You can not provide both a column list and DEFAULT VALUES, please remove one of the two",
                );
            }
            let overriding = self.optional_direct_rule(&elements, self.id_OverridingClause);
            if overriding.is_some() {
                return self.reject(
                    "OVERRIDING SYSTEM|USER VALUE can not be combined with DEFAULT VALUES, please remove one of the two",
                );
            }
        }
        true
    }

    fn check_update_set_target(&mut self, node: NodeId) -> bool {
        if !self.has_id(self.id_DotIdentifier) {
            return true;
        }
        let dots = collect_rule_nodes(self.nodes, node, self.id_DotIdentifier);
        if !dots.is_empty() {
            return self.reject("Qualified column names in UPDATE .. SET not supported");
        }
        true
    }

    fn check_numbered_parameter(&mut self, node: NodeId) -> bool {
        let elements = rule_body_elements(self.nodes, node);
        if elements.len() < 2 {
            return true;
        }
        let number_node = match unwrap_optional(self.nodes, elements[1]) {
            Some(node) => node,
            None => return true,
        };
        let text = {
            let n = self.node(number_node);
            if n.begin_tok < self.tokens.len() {
                self.tokens[n.begin_tok].text.as_str()
            } else {
                ""
            }
        };
        let valid = match parse_parameter_number(text) {
            Some(value) => {
                if profile_config(self.profile).sqlite_semantic_policy {
                    value >= 0
                } else {
                    value > 0
                }
            }
            None => false,
        };
        if !valid {
            return self.reject("Parameter numbers must be greater than 0");
        }
        true
    }

    fn check_function_argument_list(&mut self, node: NodeId) -> bool {
        if profile_config(self.profile).sqlite_semantic_policy {
            return true;
        }
        let elements = rule_body_elements(self.nodes, node);
        if elements.len() < 2 {
            return true;
        }
        let distinct_all = optional_inner(self.nodes, elements[0]);
        let arg_list = optional_inner(self.nodes, elements[1]);
        if let Some(distinct_all) = distinct_all {
            if arg_list.is_none() {
                let mut is_distinct = false;
                if self.has_id(self.id_DistinctKeyword) {
                    is_distinct = !collect_rule_nodes(
                        self.nodes,
                        distinct_all,
                        self.id_DistinctKeyword,
                    )
                    .is_empty();
                }
                return self.reject(if is_distinct {
                    "DISTINCT requires at least one argument"
                } else {
                    "ALL requires at least one argument"
                });
            }
        }
        true
    }

    fn collect_with_statements(&mut self, node: NodeId, out: &mut Vec<NodeId>, is_root: bool) {
        let kind = self.node(node).kind;
        let rule_id = self.node(node).rule_id;
        if !is_root
            && kind == NodeKind::Rule
            && rule_id == self.id_WithClause
            && self.has_id(self.id_WithClause)
        {
            return;
        }
        if kind == NodeKind::Rule
            && rule_id == self.id_WithStatement
            && self.has_id(self.id_WithStatement)
        {
            out.push(node);
            return;
        }
        let child_count = self.node(node).children.len();
        for i in 0..child_count {
            let child = self.node(node).children[i];
            self.collect_with_statements(child, out, false);
        }
    }

    fn with_statement_name(&self, ws: NodeId) -> String {
        let elements = rule_body_elements(self.nodes, ws);
        let mut name_node = None;
        for &element in &elements {
            let candidate = unwrap_optional(self.nodes, element);
            if let Some(candidate_node) = candidate {
                if is_rule(self.nodes, Some(candidate_node), self.id_ColIdOrString)
                    && self.has_id(self.id_ColIdOrString)
                {
                    name_node = Some(candidate_node);
                    break;
                }
            }
        }
        if name_node.is_none() && !elements.is_empty() {
            name_node = unwrap_optional(self.nodes, elements[0]);
        }
        let Some(name_node) = name_node else {
            return String::new();
        };
        normalize_identifier_text(first_text_of_node(
            self.nodes,
            Some(name_node),
            self.tokens,
        ))
    }

    fn check_with_clause(&mut self, node: NodeId) -> bool {
        if profile_config(self.profile).sqlite_semantic_policy {
            return true;
        }
        let mut statements = Vec::new();
        self.collect_with_statements(node, &mut statements, true);
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for ws in statements {
            let name = self.with_statement_name(ws);
            if name.is_empty() {
                continue;
            }
            if seen.contains(&name) {
                return self.reject(format!("Duplicate CTE name \"{}\"", name));
            }
            seen.insert(name);
        }
        true
    }

    fn check_select_clause(&mut self, node: NodeId) -> bool {
        if !self.has_id(self.id_TargetList) {
            return true;
        }
        let elements = rule_body_elements(self.nodes, node);
        for &element in &elements {
            let inner = optional_inner(self.nodes, element);
            if is_rule(self.nodes, inner, self.id_TargetList) {
                return true;
            }
        }
        self.reject("SELECT clause without a selection list")
    }

    // True if the expression subtree is only a column reference possibly
    // wrapped in parentheses (DuckDB ExpressionClass::COLUMN_REF).
    fn collect_pure_colrefs(&self, node: NodeId, out: &mut Vec<NodeId>) -> bool {
        let n = self.node(node);
        if n.kind == NodeKind::Rule {
            let id = n.rule_id;
            if self.has_id(self.id_ColumnReference) && id == self.id_ColumnReference {
                out.push(node);
                return true;
            }
            if !self.colref_whitelist_ids.contains(&id) {
                return false;
            }
        }
        let child_count = n.children.len();
        for i in 0..child_count {
            let child = self.node(node).children[i];
            if !self.collect_pure_colrefs(child, out) {
                return false;
            }
        }
        true
    }

    fn expression_alias_inner(&self, alias: NodeId) -> Option<NodeId> {
        let selected = self.choice_selected_child(alias)?;
        if self.nodes[selected].kind != NodeKind::Rule {
            return None;
        }
        let rule_id = self.nodes[selected].rule_id;
        if self.has_id(self.id_Expression) && rule_id == self.id_Expression {
            return Some(selected);
        }
        let is_wrapper = (self.has_id(self.id_ExpressionAsCollabel)
            && rule_id == self.id_ExpressionAsCollabel)
            || (self.has_id(self.id_ColIdExpression)
                && rule_id == self.id_ColIdExpression);
        if !is_wrapper {
            return None;
        }
        let elements = rule_body_elements(self.nodes, selected);
        for element in elements {
            let inner = unwrap_optional(self.nodes, element);
            if is_rule(self.nodes, inner, self.id_Expression) {
                return inner;
            }
        }
        None
    }

    fn count_column_reference_names(&self, colref: NodeId) -> usize {
        let n = self.node(colref);
        let mut names = 0usize;
        let end = n.end_tok.min(self.tokens.len());
        let mut i = n.begin_tok;
        while i < end {
            if self.tokens[i].text != "." {
                names += 1;
            }
            i += 1;
        }
        names
    }

    fn check_expression_statement(&mut self, node: NodeId) -> bool {
        if !self.has_id(self.id_ExpressionAlias) || !self.has_id(self.id_Expression) {
            return true;
        }
        let mut aliases = collect_rule_nodes(self.nodes, node, self.id_ExpressionAlias);
        if aliases.is_empty() {
            return true;
        }
        aliases.sort_by_key(|&alias| self.nodes[alias].begin_tok);
        let mut any_column_ref = false;
        let mut first_colref_names = 0usize;
        for alias in aliases.iter().copied() {
            let Some(inner) = self.expression_alias_inner(alias) else {
                continue;
            };
            let mut refs = Vec::new();
            if !self.collect_pure_colrefs(inner, &mut refs) {
                continue;
            }
            if refs.len() != 1 {
                continue;
            }
            if !any_column_ref {
                any_column_ref = true;
                first_colref_names = self.count_column_reference_names(refs[0]);
            }
        }
        if any_column_ref && aliases.len() > 1 {
            return self.reject(
                "Mix of table names and expressions is not supported. Use SELECT to explicitly specify what you want to query.",
            );
        }
        if any_column_ref && first_colref_names >= 4 {
            return self.reject(
                "Too many qualifiers encountered. Expected \"catalog.schema.table\" or \"schema.table\"",
            );
        }
        true
    }

    // ------------------------------------------------------------------
    // Window scoping checks: duplicate definitions, nonexistent named
    // windows, and named references (OVER w / OVER (w) / base window name).
    // ------------------------------------------------------------------
    fn collect_window_definitions(&mut self, node: NodeId, out: &mut Vec<NodeId>) {
        let kind = self.node(node).kind;
        let rule_id = self.node(node).rule_id;
        if kind == NodeKind::Rule {
            if self.has_id(self.id_SimpleSelect) && rule_id == self.id_SimpleSelect {
                return;
            }
            if self.has_id(self.id_WindowDefinition) && rule_id == self.id_WindowDefinition {
                out.push(node);
                return;
            }
        }
        let child_count = self.node(node).children.len();
        for i in 0..child_count {
            let child = self.node(node).children[i];
            self.collect_window_definitions(child, out);
        }
    }

    fn window_definition_name(&self, wd: NodeId) -> String {
        let elements = rule_body_elements(self.nodes, wd);
        for element in elements {
            let candidate = unwrap_optional(self.nodes, element);
            if is_rule(self.nodes, candidate, self.id_Identifier) {
                return identifier_from_node(
                    self.nodes,
                    candidate,
                    self.tokens,
                    self.id_Identifier,
                );
            }
        }
        identifier_from_node(self.nodes, Some(wd), self.tokens, self.id_Identifier)
    }

    fn window_reference_name(&self, node: NodeId) -> String {
        identifier_from_node(self.nodes, Some(node), self.tokens, self.id_Identifier)
    }

    fn choice_selected_child(&self, node: NodeId) -> Option<NodeId> {
        let body = rule_body(self.nodes, node)?;
        let n = self.node(body);
        if n.kind == NodeKind::Choice && !n.children.is_empty() {
            Some(n.children[0])
        } else {
            Some(body)
        }
    }

    fn parse_frame_bound(&self, bound_node: Option<NodeId>) -> ParsedBound {
        let mut result = ParsedBound::default();
        let Some(bound_node) = bound_node else {
            return result;
        };
        let mut selected = self.choice_selected_child(bound_node);
        while let Some(sel) = selected {
            if self.nodes[sel].kind == NodeKind::Rule
                && self.nodes[sel].rule_id == self.id_FrameBound
                && sel != bound_node
            {
                selected = self.choice_selected_child(sel);
            } else {
                break;
            }
        }
        let first = lower_ascii(first_text_of_node(
            self.nodes,
            Some(bound_node),
            self.tokens,
        ));
        if first == "unbounded" || first == "current" {
            if first == "unbounded" {
                let mut direction = String::new();
                let n = self.node(bound_node);
                if n.begin_tok + 1 < self.tokens.len() && n.begin_tok + 1 < n.end_tok {
                    direction = lower_ascii(&self.tokens[n.begin_tok + 1].text);
                }
                result.boundary = if direction == "preceding" {
                    FrameBoundary::UnboundedPreceding
                } else {
                    FrameBoundary::UnboundedFollowing
                };
                return result;
            }
            result.boundary = FrameBoundary::CurrentRowRange;
            return result;
        }
        result.has_expr = true;
        let n = self.node(bound_node);
        let mut last = String::new();
        if n.end_tok > n.begin_tok && n.end_tok - 1 < self.tokens.len() {
            last = lower_ascii(&self.tokens[n.end_tok - 1].text);
        }
        result.boundary = if last == "preceding" {
            FrameBoundary::ExprPrecedingRange
        } else {
            FrameBoundary::ExprFollowingRange
        };
        result
    }

    // Returns false with error set when TransformFrameClause would throw.
    fn analyze_frame_clause(&mut self, frame_clause: NodeId, frame_default: &mut bool) -> bool {
        *frame_default = false;
        let elements = rule_body_elements(self.nodes, frame_clause);
        if elements.len() < 2 {
            return true;
        }
        let framing_node = unwrap_optional(self.nodes, elements[0]);
        let extent_node = unwrap_optional(self.nodes, elements[1]);
        let (framing_node, extent_node) = match (framing_node, extent_node) {
            (Some(framing), Some(extent)) => (framing, extent),
            _ => return true,
        };
        let framing = lower_ascii(first_text_of_node(
            self.nodes,
            Some(framing_node),
            self.tokens,
        ));
        let selected_extent = self.choice_selected_child(extent_node);
        let mut single = false;
        let mut start = ParsedBound::default();
        let mut end = ParsedBound::default();
        if is_rule(self.nodes, selected_extent, self.id_BetweenFrameExtent) {
            let extent_els = rule_body_elements(self.nodes, selected_extent.unwrap());
            let mut bounds = Vec::new();
            for el in extent_els {
                let inner = unwrap_optional(self.nodes, el);
                if let Some(inner_node) = inner {
                    if self.nodes[inner_node].kind == NodeKind::Rule
                        && self.nodes[inner_node].rule_id == self.id_FrameBound
                    {
                        bounds.push(inner_node);
                    } else if self.has_id(self.id_FrameBound) {
                        let found =
                            collect_rule_nodes(self.nodes, inner_node, self.id_FrameBound);
                        if !found.is_empty() {
                            bounds.push(found[0]);
                        }
                    }
                }
            }
            if bounds.len() >= 2 {
                start = self.parse_frame_bound(Some(bounds[0]));
                end = self.parse_frame_bound(Some(bounds[1]));
            }
        } else if is_rule(self.nodes, selected_extent, self.id_SingleFrameExtent) {
            single = true;
            let mut bound = None;
            if self.has_id(self.id_FrameBound) {
                let found = collect_rule_nodes(
                    self.nodes,
                    selected_extent.unwrap(),
                    self.id_FrameBound,
                );
                if !found.is_empty() {
                    bound = Some(found[0]);
                }
            }
            start = self.parse_frame_bound(bound.or(selected_extent));
            end.boundary = FrameBoundary::Invalid;
        } else {
            return true;
        }
        if single {
            if start.boundary == FrameBoundary::ExprFollowingRange {
                return self
                    .reject("Frame starting from following row cannot end with current row");
            }
        } else {
            if start.boundary == FrameBoundary::CurrentRowRange
                && end.boundary == FrameBoundary::ExprPrecedingRange
            {
                return self.reject("Frame starting from current row cannot have preceding rows");
            }
            if start.boundary == FrameBoundary::ExprFollowingRange
                && (end.boundary == FrameBoundary::CurrentRowRange
                    || end.boundary == FrameBoundary::ExprPrecedingRange)
            {
                return self
                    .reject("Frame starting from following row cannot have preceding rows");
            }
        }
        if start.boundary == FrameBoundary::UnboundedFollowing {
            return self.reject("Frame start cannot be UNBOUNDED FOLLOWING");
        }
        if !single && end.boundary == FrameBoundary::UnboundedPreceding {
            return self.reject("Frame end cannot be UNBOUNDED PRECEDING");
        }
        if framing == "rows" || framing == "groups" {
            return true;
        }
        if framing != "range" {
            return true;
        }
        *frame_default = !start.has_expr
            && !end.has_expr
            && !single
            && start.boundary == FrameBoundary::UnboundedPreceding
            && end.boundary == FrameBoundary::CurrentRowRange;
        true
    }

    fn analyze_window_frame_definition(
        &mut self,
        wf: NodeId,
        scope: Option<&WindowScope>,
        out: &mut WindowInfo,
    ) -> bool {
        *out = WindowInfo::default();
        let mut contents = None;
        if self.has_id(self.id_WindowFrameContents) {
            let found = collect_rule_nodes(self.nodes, wf, self.id_WindowFrameContents);
            if !found.is_empty() {
                contents = Some(found[0]);
            }
        }
        let mut base_name_node = None;
        if self.has_id(self.id_BaseWindowName) {
            let bases = collect_rule_nodes(self.nodes, wf, self.id_BaseWindowName);
            let limit = contents
                .map(|contents| self.nodes[contents].begin_tok)
                .unwrap_or(usize::MAX);
            for base in bases {
                if self.nodes[base].begin_tok < limit {
                    base_name_node = Some(base);
                    break;
                }
            }
        }
        let mut has_partition = false;
        let mut has_order = false;
        let mut frame_default = true;
        if let Some(contents_id) = contents {
            let elements = rule_body_elements(self.nodes, contents_id);
            for element in elements {
                let inner = optional_inner(self.nodes, element);
                if is_rule(self.nodes, inner, self.id_WindowPartition)
                    && self.has_id(self.id_WindowPartition)
                {
                    has_partition = true;
                } else if is_rule(self.nodes, inner, self.id_OrderByClause)
                    && self.has_id(self.id_OrderByClause)
                {
                    has_order = true;
                } else if is_rule(self.nodes, inner, self.id_FrameClause)
                    && self.has_id(self.id_FrameClause)
                {
                    if !self.analyze_frame_clause(inner.unwrap(), &mut frame_default) {
                        return false;
                    }
                }
            }
        }
        let frame_nondefault = !frame_default;
        if let Some(base_name_node) = base_name_node {
            let name = self.window_reference_name(base_name_node);
            if name == "partition" || name == "range" || name == "rows" || name == "groups" {
                return self.reject(format!("Invalid window name \"{}\"", name));
            }
            let base = match scope {
                Some(scope) => match scope.windows.get(&name) {
                    Some(base) => *base,
                    None => {
                        return self.reject(format!("window \"{}\" does not exist", name));
                    }
                },
                None => {
                    return self.reject(format!("window \"{}\" does not exist", name));
                }
            };
            if base.frame_nondefault {
                return self.reject(format!(
                    "cannot copy window \"{}\" because it has a frame clause",
                    name
                ));
            }
            if base.has_order_by && has_order {
                return self
                    .reject(format!("Cannot override ORDER BY clause of window \"{}\"", name));
            }
            if base.has_partition_by && has_partition {
                return self.reject(format!(
                    "Cannot override PARTITION BY clause of window \"{}\"",
                    name
                ));
            }
            out.has_order_by = base.has_order_by || has_order;
            out.has_partition_by = base.has_partition_by || has_partition;
            out.frame_nondefault = frame_nondefault;
        } else {
            out.has_order_by = has_order;
            out.has_partition_by = has_partition;
            out.frame_nondefault = frame_nondefault;
        }
        true
    }

    fn find_direct_rule_child(&self, rule: NodeId, rule_id: u32) -> Option<NodeId> {
        if !self.has_id(rule_id) {
            return None;
        }
        let elements = rule_body_elements(self.nodes, rule);
        for element in elements {
            let candidate = unwrap_optional(self.nodes, element);
            if is_rule(self.nodes, candidate, rule_id) {
                return candidate;
            }
        }
        None
    }

    fn check_simple_select(&mut self, node: NodeId) -> bool {
        let mut scope = WindowScope {
            windows: HashMap::new(),
            id: self.next_scope_id,
        };
        self.next_scope_id += 1;
        let elements = rule_body_elements(self.nodes, node);
        let mut window_clause = None;
        let mut window_clause_index = 0usize;
        for (i, element) in elements.iter().enumerate() {
            let inner = optional_inner(self.nodes, *element);
            if is_rule(self.nodes, inner, self.id_WindowClause) {
                window_clause = inner;
                window_clause_index = i;
                break;
            }
        }
        if let Some(window_clause) = window_clause {
            let mut defs = Vec::new();
            self.collect_window_definitions(window_clause, &mut defs);
            defs.sort_by_key(|&def| self.nodes[def].begin_tok);
            for def in defs {
                let wf = self.find_direct_rule_child(def, self.id_WindowFrameDefinition);
                let mut info = WindowInfo::default();
                if let Some(wf) = wf {
                    if !self.analyze_window_frame_definition(wf, Some(&scope), &mut info) {
                        return false;
                    }
                }
                // References / nested queries inside the definition still see
                // only previously registered windows.
                if !self.walk_scoped(def, Some(&scope)) {
                    return false;
                }
                let name = self.window_definition_name(def);
                if scope.windows.contains_key(&name) {
                    return self.reject(format!("window \"{}\" is already defined", name));
                }
                scope.windows.insert(name, info);
            }
        }
        for (i, element) in elements.iter().enumerate() {
            if window_clause.is_some() && i == window_clause_index {
                continue;
            }
            if !self.walk_scoped(*element, Some(&scope)) {
                return false;
            }
        }
        true
    }

    fn walk_scoped(&mut self, node: NodeId, scope: Option<&WindowScope>) -> bool {
        let scope_id = scope.map(|scope| scope.id).unwrap_or(0);
        if !self.seen_scoped.insert((node, scope_id)) {
            return true;
        }
        let kind = self.node(node).kind;
        let rule_id = self.node(node).rule_id;
        if kind == NodeKind::Rule {
            if rule_id == self.id_SimpleSelect && self.has_id(self.id_SimpleSelect) {
                return self.check_simple_select(node);
            }
            if rule_id == self.id_WindowFrameDefinition
                && self.has_id(self.id_WindowFrameDefinition)
            {
                let mut unused = WindowInfo::default();
                if !self.analyze_window_frame_definition(node, scope, &mut unused) {
                    return false;
                }
            }
            let mut is_ref = false;
            let mut is_base = false;
            let mut is_parens_ref = false;
            if self.has_id(self.id_IdentifierWindowFrame)
                && rule_id == self.id_IdentifierWindowFrame
            {
                is_ref = true;
            } else if self.has_id(self.id_ParensIdentifier)
                && rule_id == self.id_ParensIdentifier
            {
                is_ref = true;
                is_parens_ref = true;
            } else if self.has_id(self.id_BaseWindowName) && rule_id == self.id_BaseWindowName {
                is_ref = true;
                is_base = true;
            }
            if is_ref {
                let name = self.window_reference_name(node);
                if is_base
                    && (name == "partition"
                        || name == "range"
                        || name == "rows"
                        || name == "groups")
                {
                    return self.reject(format!("Invalid window name \"{}\"", name));
                }
                match scope {
                    None => {
                        return self.reject(format!("window \"{}\" does not exist", name));
                    }
                    Some(scope) => match scope.windows.get(&name) {
                        None => {
                            return self
                                .reject(format!("window \"{}\" does not exist", name));
                        }
                        Some(info) => {
                            if is_parens_ref && info.frame_nondefault {
                                return self.reject(format!(
                                    "cannot copy window \"{}\" because it has a frame clause",
                                    name
                                ));
                            }
                        }
                    },
                }
                return true;
            }
        }
        let child_count = self.node(node).children.len();
        for i in 0..child_count {
            let child = self.node(node).children[i];
            if !self.walk_scoped(child, scope) {
                return false;
            }
        }
        true
    }

    fn run(&mut self, root: NodeId) -> bool {
        if !self.walk_global(root, false) {
            return false;
        }
        if !profile_config(self.profile).sqlite_semantic_policy
            && !self.walk_scoped(root, None)
        {
            return false;
        }
        true
    }
}

/// Runs the parser-stage checks; returns true when accepted, otherwise fills
/// `error_message` with the first DuckDB-compatible ParserException text.
pub fn validate_semantics(
    spec: &GrammarSpec,
    tokens: &[Token],
    nodes: &[Node],
    root: NodeId,
    error_message: &mut String,
) -> bool {
    validate_semantics_with_profile(
        spec,
        tokens,
        nodes,
        root,
        error_message,
        DialectProfile::DuckDb,
    )
}

/// Profile-aware parser-stage validation.  The SQLite profile skips the
/// DuckDB-specific PEGTransformer checks that SQLite's parser accepts as
/// syntax (see docs/SQLITE-SUPERSET.md); the qualified UPDATE SET target check
/// is kept because SQLite itself rejects qualified SET targets.
pub fn validate_semantics_with_profile(
    spec: &GrammarSpec,
    tokens: &[Token],
    nodes: &[Node],
    root: NodeId,
    error_message: &mut String,
    profile: DialectProfile,
) -> bool {
    let mut checker = Checker::new(spec, tokens, nodes, profile);
    if !checker.run(root) {
        *error_message = checker.error.clone();
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{GrammarSpec, NodeKind, TokenType};

    static RULE_NAMES: [&str; 3] = ["ColumnDefinition", "Type", "CascadeKeyAction"];
    static LITERALS: [crate::types::LiteralEntry; 0] = [];
    static SPEC: GrammarSpec = GrammarSpec {
        literals: &LITERALS,
        max_literal_length: 0,
        rule_names: &RULE_NAMES,
    };

    fn token(text: &str) -> Token {
        Token {
            token_type: TokenType::Identifier,
            text: text.to_string(),
            offset: 0,
            length: text.len(),
            ..Token::default()
        }
    }

    #[test]
    fn normalize_identifier_text_unquotes_and_lowercases() {
        assert_eq!(normalize_identifier_text("Foo"), "foo");
        assert_eq!(normalize_identifier_text("\"A\"\"B\""), "a\"b");
        assert_eq!(normalize_identifier_text("`X`"), "x");
        assert_eq!(normalize_identifier_text("'Y'"), "y");
    }

    #[test]
    fn parse_parameter_number_matches_duckdb_rules() {
        assert_eq!(parse_parameter_number("1"), Some(1));
        assert_eq!(parse_parameter_number("1_000"), Some(1000));
        assert_eq!(parse_parameter_number("0"), Some(0));
        assert_eq!(parse_parameter_number(""), None);
        assert_eq!(parse_parameter_number("1_"), None);
        assert_eq!(parse_parameter_number("_1"), None);
        assert_eq!(parse_parameter_number("a"), None);
        assert_eq!(
            parse_parameter_number("9223372036854775808"),
            None
        );
    }

    #[test]
    fn column_definition_without_type_is_rejected() {
        // ColumnDefinition rule (rule id 0) with an empty sequence body.
        let tokens = vec![token("a"), Token::default()];
        let mut nodes: Vec<Node> = Vec::new();
        let seq = 0usize;
        nodes.push(Node::new(NodeKind::Sequence, 0, 0, 0, 0, vec![]));
        let rule = 1usize;
        nodes.push(Node::new(NodeKind::Rule, 0, 0, 0, 0, vec![seq]));
        let mut err = String::new();
        assert!(!validate_semantics(&SPEC, &tokens, &nodes, rule, &mut err));
        assert!(err.contains("must have a type or be defined as a GENERATED column"));
    }

    #[test]
    fn cascade_key_action_is_rejected() {
        let tokens = vec![token("CASCADE"), Token::default()];
        let mut nodes: Vec<Node> = Vec::new();
        let body = 0usize;
        nodes.push(Node::new(NodeKind::Literal, 0, 1, 0, 1, vec![]));
        let rule = 1usize;
        nodes.push(Node::new(NodeKind::Rule, 2, 0, 0, 1, vec![body]));
        let mut err = String::new();
        assert!(!validate_semantics(&SPEC, &tokens, &nodes, rule, &mut err));
        assert_eq!(
            err,
            "FOREIGN KEY constraints cannot use CASCADE, SET NULL or SET DEFAULT"
        );
    }
}

#[cfg(test)]
mod profile_policy_tests {
    use super::*;
    use crate::types::DialectProfile;

    #[test]
    fn normalize_identifier_text_unquotes_bracket_identifiers() {
        assert_eq!(normalize_identifier_text("[Col One]"), "col one");
    }

    #[test]
    fn sqlite_profile_relaxes_column_type_and_fk_action_checks() {
        static RULE_NAMES: [&str; 3] = ["ColumnDefinition", "Type", "CascadeKeyAction"];
        let spec = GrammarSpec {
            literals: &[],
            max_literal_length: 0,
            rule_names: &RULE_NAMES,
        };
        let tokens = vec![
            Token {
                token_type: crate::types::TokenType::Identifier,
                text: "a".to_string(),
                length: 1,
                ..Token::default()
            },
            Token::default(),
        ];
        // ColumnDefinition (rule 0) with an empty body.
        let mut nodes: Vec<Node> = Vec::new();
        let seq = 0usize;
        nodes.push(Node::new(NodeKind::Sequence, 0, 0, 0, 0, vec![]));
        let rule = 1usize;
        nodes.push(Node::new(NodeKind::Rule, 0, 0, 0, 0, vec![seq]));
        let mut err = String::new();
        assert!(!validate_semantics_with_profile(
            &spec,
            &tokens,
            &nodes,
            rule,
            &mut err,
            DialectProfile::DuckDb,
        ));
        err.clear();
        assert!(validate_semantics_with_profile(
            &spec,
            &tokens,
            &nodes,
            rule,
            &mut err,
            DialectProfile::Sqlite,
        ));

        // CascadeKeyAction (rule 2).
        let body = 0usize;
        nodes.push(Node::new(NodeKind::Literal, 0, 1, 0, 1, vec![]));
        let cascade_rule = nodes.len();
        nodes.push(Node::new(NodeKind::Rule, 2, 0, 0, 1, vec![body]));
        let mut err = String::new();
        assert!(!validate_semantics_with_profile(
            &spec,
            &tokens,
            &nodes,
            cascade_rule,
            &mut err,
            DialectProfile::DuckDb,
        ));
        err.clear();
        assert!(validate_semantics_with_profile(
            &spec,
            &tokens,
            &nodes,
            cascade_rule,
            &mut err,
            DialectProfile::Sqlite,
        ));
    }
}

//! Rust backend: compiles the loaded PEG grammar IR into standalone Rust
//! parser functions and static literal/rule tables.  The generated file
//! contains only grammar-driven control flow (no runtime `.gram` parsing, no
//! hand-written SQL recognition rules); tokenizer semantics, atomic matchers,
//! parse-tree storage and parser-stage checks live in `crates/runtime`.

use crate::backend::{Backend, CodegenProfile, GeneratedFile};
use crate::overrides::{find_override, is_terminal_override, TerminalOverride};
use dendro_peg_grammar::{
    expand_rule, expr_references, Expr, GrammarError, LoadedGrammar, SuggestionState,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct RustBackend;

const MEMOIZED_RULES: &[&str] = &[
    "Expression",
    "TableRef",
    "ParensTableRef",
    "Identifier",
    "ColId",
    "CatalogQualification",
    "SchemaQualification",
    "ReservedSchemaQualification",
];

struct GenContext<'a> {
    loaded: &'a LoadedGrammar,
    defs: Vec<String>,
    extra_decls: Vec<String>,
    next_id: usize,
}

impl<'a> GenContext<'a> {
    fn fresh_name(&mut self) -> String {
        let name = format!("pe_{}", self.next_id);
        self.next_id += 1;
        name
    }

    fn literal_id(&self, text: &str) -> Result<u16, GrammarError> {
        let info = self.loaded.literal_table.lookup(text);
        if info.id == 0 {
            return Err(GrammarError::new(format!(
                "literal '{}' not found in literal table",
                text
            )));
        }
        Ok(info.id)
    }

    fn emit_expr(&mut self, expr: &Expr) -> Result<String, GrammarError> {
        let name = self.fresh_name();
        let expr_id = self.next_id - 1;
        let body = match expr {
            Expr::Literal(text) => {
                let id = self.literal_id(text)?;
                format!("    s.match_literal({})\n", id)
            }
            Expr::Reference(rule_name) => {
                format!("    match_{}(s)\n", rule_name)
            }
            Expr::FunctionCall { name, .. } => {
                return Err(GrammarError::new(format!(
                    "unexpanded function call '{}' in Rust codegen",
                    name
                )));
            }
            Expr::Regex(text) => {
                return Err(GrammarError::new(format!(
                    "REGEX operator not supported in PEG grammar (reached expression {})",
                    text
                )));
            }
            Expr::Sequence(children) => {
                if children.is_empty() {
                    "    Ok(Some(s.make_sequence(&[])))\n".to_string()
                } else {
                    let mut child_fns = Vec::new();
                    for child in children {
                        child_fns.push(self.emit_expr(child)?);
                    }
                    let mut body = String::new();
                    body.push_str("    let start = s.pos;\n");
                    let mut arg_names = Vec::new();
                    for (idx, fn_name) in child_fns.iter().enumerate() {
                        let var = format!("c{}", idx);
                        body.push_str(&format!(
                            "    let Some({}) = {}(s)? else {{\n        s.pos = start;\n        return Ok(None);\n    }};\n",
                            var, fn_name
                        ));
                        arg_names.push(var);
                    }
                    body.push_str(&format!(
                        "    Ok(Some(s.make_sequence(&[{}])))\n",
                        arg_names.join(", ")
                    ));
                    body
                }
            }
            Expr::Choice(children) => {
                if children.is_empty() {
                    "    Ok(None)\n".to_string()
                } else if children.iter().all(|c| matches!(c, Expr::Literal(_))) {
                    let mut ids = Vec::new();
                    for child in children {
                        match child {
                            Expr::Literal(text) => ids.push(self.literal_id(text)?),
                            _ => unreachable!(),
                        }
                    }
                    ids.sort_unstable();
                    ids.dedup();
                    let array_name = format!("K_LIT_SET_{}", expr_id);
                    let values = ids
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.extra_decls.push(format!(
                        "static {}: [u16; {}] = [{}];\n",
                        array_name,
                        ids.len(),
                        values
                    ));
                    format!("    s.match_literal_set(&{})\n", array_name)
                } else {
                    let mut child_fns = Vec::new();
                    for child in children {
                        child_fns.push(self.emit_expr(child)?);
                    }
                    let mut body = String::new();
                    body.push_str("    let start = s.pos;\n");
                    for (idx, fn_name) in child_fns.iter().enumerate() {
                        body.push_str(&format!(
                            "    if let Some(c) = {}(s)? {{\n        return Ok(Some(s.make_choice({}, c)));\n    }}\n",
                            fn_name, idx
                        ));
                        body.push_str("    s.pos = start;\n");
                    }
                    body.push_str("    Ok(None)\n");
                    body
                }
            }
            Expr::Optional(child) => {
                let child_fn = self.emit_expr(child)?;
                format!(
                    "    let start = s.pos;\n    let child = {}(s)?;\n    if let Some(c) = child {{\n        return Ok(Some(s.make_optional(Some(c))));\n    }}\n    s.pos = start;\n    Ok(Some(s.make_optional(None)))\n",
                    child_fn
                )
            }
            Expr::Repeat(child) => {
                let child_fn = self.emit_expr(child)?;
                format!(
                    "    let start = s.pos;\n    let mut items: Vec<NodeId> = Vec::new();\n    loop {{\n        let p0 = s.pos;\n        let child = {}(s)?;\n        let Some(c) = child else {{\n            s.pos = p0;\n            break;\n        }};\n        items.push(c);\n        if s.pos == p0 {{\n            break;\n        }}\n    }}\n    if items.is_empty() {{\n        s.pos = start;\n        return Ok(None);\n    }}\n    Ok(Some(s.make_repeat(&items)))\n",
                    child_fn
                )
            }
            Expr::OptionalRepeat(child) => {
                let child_fn = self.emit_expr(child)?;
                format!(
                    "    let start = s.pos;\n    let mut items: Vec<NodeId> = Vec::new();\n    loop {{\n        let p0 = s.pos;\n        let child = {}(s)?;\n        let Some(c) = child else {{\n            s.pos = p0;\n            break;\n        }};\n        items.push(c);\n        if s.pos == p0 {{\n            break;\n        }}\n    }}\n    if items.is_empty() {{\n        s.pos = start;\n    }}\n    Ok(Some(s.make_optional_repeat(&items)))\n",
                    child_fn
                )
            }
        };
        self.defs.push(format!(
            "fn {}(s: &mut MatchState<'_>) -> Result<Option<NodeId>, ParseError> {{\n{}}}\n",
            name, body
        ));
        Ok(name)
    }
}

fn rust_escape_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:04x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn suggestion_rust(state: SuggestionState) -> &'static str {
    match state {
        SuggestionState::Variable => "Variable",
        SuggestionState::CatalogName => "CatalogName",
        SuggestionState::SchemaName => "SchemaName",
        SuggestionState::TableName => "TableName",
        SuggestionState::TypeName => "TypeName",
        SuggestionState::ColumnName => "ColumnName",
        SuggestionState::FileName => "FileName",
        SuggestionState::ScalarFunctionName => "ScalarFunctionName",
        SuggestionState::TableFunctionName => "TableFunctionName",
        SuggestionState::PragmaName => "PragmaName",
        SuggestionState::SettingName => "SettingName",
        SuggestionState::BareLabel => "BareLabel",
    }
}

fn override_body(kind: TerminalOverride) -> String {
    match kind {
        TerminalOverride::Identifier(state) => format!(
            "s.match_identifier(SuggestionState::{})",
            suggestion_rust(state)
        ),
        TerminalOverride::ReservedIdentifier(state) => format!(
            "s.match_reserved_identifier(SuggestionState::{})",
            suggestion_rust(state)
        ),
        TerminalOverride::NumberLiteral => "s.match_number_literal()".to_string(),
        TerminalOverride::DottedName => "s.match_dotted_name()".to_string(),
        TerminalOverride::StringLiteral => "s.match_string_literal()".to_string(),
        TerminalOverride::OperatorLiteral => "s.match_operator(false)".to_string(),
        TerminalOverride::AnyOperatorLiteral => "s.match_operator(true)".to_string(),
        TerminalOverride::EndOfInput => "s.match_end_of_input()".to_string(),
    }
}

impl RustBackend {
    fn collect_rules(
        loaded: &LoadedGrammar,
    ) -> Result<(BTreeSet<String>, BTreeMap<String, Expr>), GrammarError> {
        let mut needed: BTreeSet<String> = BTreeSet::new();
        let mut expanded: BTreeMap<String, Expr> = BTreeMap::new();
        let mut stack = vec!["Program".to_string()];
        while let Some(name) = stack.pop() {
            if needed.contains(&name) {
                continue;
            }
            needed.insert(name.clone());
            if is_terminal_override(&name) {
                // Terminal rule bodies are never compiled (DuckDB overrides
                // them before constructing matchers); this skips regexes and
                // ignored `!` tokens in e.g. PlainIdentifier.  EndOfInput is
                // an implicit override with no rule definition in the grammar.
                continue;
            }
            if !loaded.grammar.contains(&name) {
                return Err(GrammarError::new(format!(
                    "grammar rule '{}' does not exist",
                    name
                )));
            }
            let expr = expand_rule(&loaded.grammar, &name)?;
            let mut refs = Vec::new();
            expr_references(&expr, &mut refs);
            for reference in refs {
                if !needed.contains(&reference) {
                    stack.push(reference);
                }
            }
            expanded.insert(name, expr);
        }
        Ok((needed, expanded))
    }
}

impl Backend for RustBackend {
    fn name(&self) -> &'static str {
        "rust"
    }

    fn generate_with_profile(
        &self,
        loaded: &LoadedGrammar,
        profile: CodegenProfile,
    ) -> Result<Vec<GeneratedFile>, GrammarError> {
        let (needed, expanded) = Self::collect_rules(loaded)?;
        if !needed.contains("Program") {
            return Err(GrammarError::new("grammar is missing root rule 'Program'"));
        }
        if !needed.contains("TopLevelStatement") {
            return Err(GrammarError::new(
                "grammar is missing required rule 'TopLevelStatement'",
            ));
        }

        // Deterministic rule ids sorted by name.
        let rule_names: Vec<String> = needed.iter().cloned().collect();

        let mut ctx = GenContext {
            loaded,
            defs: Vec::new(),
            extra_decls: Vec::new(),
            next_id: 0,
        };
        let memoized: BTreeSet<&str> = MEMOIZED_RULES.iter().copied().collect();

        // Emit match_<Rule> functions.
        for name in &rule_names {
            let is_memo = memoized.contains(name.as_str());
            let body_call = if is_terminal_override(name) {
                let kind = find_override(name)
                    .ok_or_else(|| GrammarError::new(format!("missing override for {}", name)))?;
                override_body(kind)
            } else {
                let expr = expanded.get(name).ok_or_else(|| {
                    GrammarError::new(format!("missing expanded expression for {}", name))
                })?;
                let fn_name = ctx.emit_expr(expr)?;
                format!("{}(s)", fn_name)
            };
            let mut body_code = String::new();
            body_code.push_str("    let start = s.pos;\n");
            if is_memo {
                body_code.push_str(&format!(
                    "    if let Some(memo) = s.memo_lookup(R_{}, start) {{\n        if memo.node.is_some() {{\n            s.pos = memo.end_pos;\n        }}\n        return Ok(memo.node);\n    }}\n",
                    name
                ));
            }
            body_code.push_str(&format!("    let body = {}?;\n", body_call));
            body_code.push_str(&format!(
                "    let node = match body {{\n        Some(b) => Some(s.make_rule(R_{}, b, start, s.pos)),\n        None => None,\n    }};\n",
                name
            ));
            body_code.push_str("    if node.is_none() {\n        s.pos = start;\n    }\n");
            if is_memo {
                body_code.push_str(&format!(
                    "    s.memo_store(R_{}, start, node, if node.is_some() {{ s.pos }} else {{ start }});\n",
                    name
                ));
            }
            body_code.push_str("    Ok(node)\n");
            ctx.defs.push(format!(
                "fn match_{}(s: &mut MatchState<'_>) -> Result<Option<NodeId>, ParseError> {{\n{}}}\n",
                name, body_code
            ));
        }

        let mut out = String::new();
        out.push_str("// AUTO-GENERATED by dendro-peg-codegen (Rust backend) from the vendored\n");
        out.push_str("// DuckDB v2.0.1 PEG grammar. Do not edit; regenerate with scripts/regen.sh.\n");
        out.push_str("//\n");
        out.push_str("// All syntax acceptance is driven by the compiled literal/rule tables and\n");
        out.push_str("// generated functions below; no runtime grammar file IO and no hand-written\n");
        out.push_str("// SQL recognition rules.\n\n");
        out.push_str("use dendro_peg_runtime::{\n");
        out.push_str("    parse, parse_bytes, GrammarSpec, LiteralEntry, MatchState, NodeId, ParseError,\n");
        out.push_str("    ParseOutcome, SuggestionState,\n");
        out.push_str("};\n\n");

        for (idx, name) in rule_names.iter().enumerate() {
            out.push_str(&format!("const R_{}: u32 = {};\n", name, idx));
        }
        out.push('\n');

        out.push_str(&format!(
            "static K_LITERALS: [LiteralEntry; {}] = [\n",
            loaded.literal_table.entries.len()
        ));
        for entry in &loaded.literal_table.entries {
            out.push_str(&format!(
                "    LiteralEntry {{ text: {}, id: {}, flags: {} }},\n",
                rust_escape_string(&entry.text),
                entry.info.id,
                entry.info.flags
            ));
        }
        out.push_str("];\n\n");

        out.push_str(&format!(
            "static K_RULE_NAMES: [&str; {}] = [\n",
            rule_names.len()
        ));
        for name in &rule_names {
            out.push_str(&format!("    {},\n", rust_escape_string(name)));
        }
        out.push_str("];\n\n");

        out.push_str(&format!(
            "static K_GRAMMAR_SPEC: GrammarSpec = GrammarSpec {{\n    literals: &K_LITERALS,\n    max_literal_length: {},\n    rule_names: &K_RULE_NAMES,\n}};\n\n",
            loaded.literal_table.max_literal_length
        ));

        for decl in &ctx.extra_decls {
            out.push_str(decl);
        }
        out.push('\n');

        for def in &ctx.defs {
            out.push_str(def);
            out.push('\n');
        }

        out.push_str("pub fn grammar_spec() -> &'static GrammarSpec {\n    &K_GRAMMAR_SPEC\n}\n\n");
        match profile {
            CodegenProfile::DuckDb => {
                out.push_str("pub fn parse_sql_bytes(sql: &[u8]) -> ParseOutcome {\n    parse_bytes(&K_GRAMMAR_SPEC, sql, match_Program, \"duckdb-v2.0.1\")\n}\n\n");
                out.push_str("pub fn parse_sql(sql: &str) -> ParseOutcome {\n    parse(&K_GRAMMAR_SPEC, sql, match_Program, \"duckdb-v2.0.1\")\n}\n\n");
                out.push_str("pub fn parse_sql_tree_bytes(sql: &[u8]) -> Result<dendro_peg_runtime::ParseTree, ParseOutcome> {\n    dendro_peg_runtime::parse_tree_bytes(&K_GRAMMAR_SPEC, sql, match_Program, \"duckdb-v2.0.1\")\n}\n\n");
                out.push_str("pub fn parse_sql_tree(sql: &str) -> Result<dendro_peg_runtime::ParseTree, ParseOutcome> {\n    parse_sql_tree_bytes(sql.as_bytes())\n}\n");
            }
            CodegenProfile::Sqlite => {
                out.push_str("pub fn parse_sql_bytes(sql: &[u8]) -> ParseOutcome {\n    dendro_peg_runtime::parse_bytes_with_profile(&K_GRAMMAR_SPEC, sql, match_Program, \"duckdb-v2.0.1-sqlite\", dendro_peg_runtime::DialectProfile::Sqlite)\n}\n\n");
                out.push_str("pub fn parse_sql(sql: &str) -> ParseOutcome {\n    dendro_peg_runtime::parse_with_profile(&K_GRAMMAR_SPEC, sql, match_Program, \"duckdb-v2.0.1-sqlite\", dendro_peg_runtime::DialectProfile::Sqlite)\n}\n\n");
                out.push_str("pub fn parse_sql_tree_bytes(sql: &[u8]) -> Result<dendro_peg_runtime::ParseTree, ParseOutcome> {\n    dendro_peg_runtime::parse_tree_bytes_with_profile(&K_GRAMMAR_SPEC, sql, match_Program, \"duckdb-v2.0.1-sqlite\", dendro_peg_runtime::DialectProfile::Sqlite)\n}\n\n");
                out.push_str("pub fn parse_sql_tree(sql: &str) -> Result<dendro_peg_runtime::ParseTree, ParseOutcome> {\n    parse_sql_tree_bytes(sql.as_bytes())\n}\n");
            }
        }

        Ok(vec![
            GeneratedFile {
                relative_path: "duckdb_peg_parser.rs".to_string(),
                contents: out,
            },
            GeneratedFile {
                relative_path: "inlined_grammar.gram".to_string(),
                contents: loaded.combined_contents.clone(),
            },
        ])
    }
}

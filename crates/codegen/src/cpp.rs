//! C++ backend: compiles the loaded PEG grammar IR into standalone C++ parser
//! functions and static literal/rule tables.  The generated file contains only
//! grammar-driven control flow (no runtime .gram parsing, no hand-written SQL
//! recognition rules); terminal matchers and tokenizer semantics live in the
//! shared runtime.

use crate::backend::{Backend, CodegenProfile, GeneratedFile};
use crate::overrides::{find_override, is_terminal_override, TerminalOverride};
use dendro_peg_grammar::{
    expand_rule, expr_references, Expr, GrammarError, LoadedGrammar, SuggestionState,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct CppBackend;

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
    decls: Vec<String>,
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
        let body = match expr {
            Expr::Literal(text) => {
                let id = self.literal_id(text)?;
                format!("    return s.match_literal({});\n", id)
            }
            Expr::Reference(rule_name) => {
                format!("    return match_{}(s);\n", rule_name)
            }
            Expr::FunctionCall { name, .. } => {
                return Err(GrammarError::new(format!(
                    "unexpanded function call '{}' in C++ codegen",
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
                    "    return s.make_sequence(std::initializer_list<dendro_peg::Node*>{});\n"
                        .to_string()
                } else {
                    let mut child_fns = Vec::new();
                    for child in children {
                        child_fns.push(self.emit_expr(child)?);
                    }
                    let mut body = String::new();
                    body.push_str("    const size_t start = s.pos;\n");
                    let mut arg_names = Vec::new();
                    for (idx, fn_name) in child_fns.iter().enumerate() {
                        let var = format!("c{}", idx);
                        body.push_str(&format!(
                            "    dendro_peg::Node* {} = {}(s);\n",
                            var, fn_name
                        ));
                        body.push_str(&format!(
                            "    if (!{}) {{ s.pos = start; return nullptr; }}\n",
                            var
                        ));
                        arg_names.push(var);
                    }
                    body.push_str(&format!(
                        "    return s.make_sequence({{{}}});\n",
                        arg_names.join(", ")
                    ));
                    body
                }
            }
            Expr::Choice(children) => {
                if children.iter().all(|c| matches!(c, Expr::Literal(_))) {
                    let mut ids = Vec::new();
                    for child in children {
                        match child {
                            Expr::Literal(text) => ids.push(self.literal_id(text)?),
                            _ => unreachable!(),
                        }
                    }
                    ids.sort_unstable();
                    ids.dedup();
                    let array_name = format!("kLitSet_{}", self.next_id - 1);
                    let values = ids
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.extra_decls.push(format!(
                        "static const uint16_t {}[] = {{{}}};\n",
                        array_name, values
                    ));
                    format!(
                        "    return s.match_literal_set({}, sizeof({}) / sizeof({}[0]));\n",
                        array_name, array_name, array_name
                    )
                } else {
                    let mut child_fns = Vec::new();
                    for child in children {
                        child_fns.push(self.emit_expr(child)?);
                    }
                    let mut body = String::new();
                    body.push_str("    const size_t start = s.pos;\n");
                    body.push_str("    dendro_peg::Node* c = nullptr;\n");
                    for (idx, fn_name) in child_fns.iter().enumerate() {
                        body.push_str(&format!("    c = {}(s);\n", fn_name));
                        body.push_str(&format!(
                            "    if (c) {{ return s.make_choice({}, c); }}\n",
                            idx
                        ));
                        body.push_str("    s.pos = start;\n");
                    }
                    body.push_str("    return nullptr;\n");
                    body
                }
            }
            Expr::Optional(child) => {
                let child_fn = self.emit_expr(child)?;
                format!(
                    "    const size_t start = s.pos;\n    dendro_peg::Node* c = {}(s);\n    if (c) {{ return s.make_optional(c); }}\n    s.pos = start;\n    return s.make_optional(nullptr);\n",
                    child_fn
                )
            }
            Expr::Repeat(child) => {
                let child_fn = self.emit_expr(child)?;
                format!(
                    "    const size_t start = s.pos;\n    std::vector<dendro_peg::Node*> items;\n    while (true) {{\n        const size_t p0 = s.pos;\n        dendro_peg::Node* c = {}(s);\n        if (!c) {{ s.pos = p0; break; }}\n        items.push_back(c);\n        if (s.pos == p0) break;\n    }}\n    if (items.empty()) {{ s.pos = start; return nullptr; }}\n    return s.make_repeat(items);\n",
                    child_fn
                )
            }
            Expr::OptionalRepeat(child) => {
                let child_fn = self.emit_expr(child)?;
                format!(
                    "    const size_t start = s.pos;\n    std::vector<dendro_peg::Node*> items;\n    while (true) {{\n        const size_t p0 = s.pos;\n        dendro_peg::Node* c = {}(s);\n        if (!c) {{ s.pos = p0; break; }}\n        items.push_back(c);\n        if (s.pos == p0) break;\n    }}\n    if (items.empty()) {{ s.pos = start; }}\n    return s.make_optional_repeat(items);\n",
                    child_fn
                )
            }
        };
        self.decls
            .push(format!("static dendro_peg::Node* {}(dendro_peg::MatchState& s);\n", name));
        self.defs.push(format!(
            "static dendro_peg::Node* {}(dendro_peg::MatchState& s) {{\n{}}}\n",
            name, body
        ));
        Ok(name)
    }
}

fn cpp_escape_bytes(text: &str) -> String {
    let mut out = String::from("\"");
    for &byte in text.as_bytes() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(byte as char),
            _ => out.push_str(&format!("\\{:03o}", byte)),
        }
    }
    out.push('"');
    out
}

fn suggestion_cpp(state: SuggestionState) -> &'static str {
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
            "s.match_identifier(dendro_peg::SuggestionState::{})",
            suggestion_cpp(state)
        ),
        TerminalOverride::ReservedIdentifier(state) => format!(
            "s.match_reserved_identifier(dendro_peg::SuggestionState::{})",
            suggestion_cpp(state)
        ),
        TerminalOverride::NumberLiteral => "s.match_number_literal()".to_string(),
        TerminalOverride::DottedName => "s.match_dotted_name()".to_string(),
        TerminalOverride::StringLiteral => "s.match_string_literal()".to_string(),
        TerminalOverride::OperatorLiteral => "s.match_operator(false)".to_string(),
        TerminalOverride::AnyOperatorLiteral => "s.match_operator(true)".to_string(),
        TerminalOverride::EndOfInput => "s.match_end_of_input()".to_string(),
    }
}

impl CppBackend {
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

impl Backend for CppBackend {
    fn name(&self) -> &'static str {
        "cpp"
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
        let mut rule_ids: HashMap<String, usize> = HashMap::new();
        for (idx, name) in rule_names.iter().enumerate() {
            rule_ids.insert(name.clone(), idx);
        }

        let mut ctx = GenContext {
            loaded,
            decls: Vec::new(),
            defs: Vec::new(),
            extra_decls: Vec::new(),
            next_id: 0,
        };
        let memoized: BTreeSet<&str> = MEMOIZED_RULES.iter().copied().collect();

        // Emit match_<Rule> functions.
        for name in &rule_names {
            let rule_id = rule_ids[name];
            let is_memo = memoized.contains(name.as_str());
            let mut body_code = String::new();
            body_code.push_str("    const size_t start = s.pos;\n");
            if is_memo {
                body_code.push_str(&format!(
                    "    dendro_peg::MemoResult memo = s.memo_lookup(R_{}, start);\n",
                    name
                ));
                body_code.push_str(
                    "    if (memo.hit) { if (memo.node) { s.pos = memo.end_pos; } return memo.node; }\n",
                );
            }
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
            body_code.push_str(&format!(
                "    dendro_peg::Node* body = {};\n",
                body_call
            ));
            body_code.push_str(&format!(
                "    dendro_peg::Node* node = body ? s.make_rule(R_{}, body, start, s.pos) : nullptr;\n",
                name
            ));
            body_code.push_str("    if (!node) { s.pos = start; }\n");
            if is_memo {
                body_code.push_str(&format!(
                    "    s.memo_store(R_{}, start, node, node ? s.pos : start);\n",
                    name
                ));
            }
            body_code.push_str("    return node;\n");
            ctx.decls.push(format!(
                "static dendro_peg::Node* match_{}(dendro_peg::MatchState& s);\n",
                name
            ));
            ctx.defs.push(format!(
                "static dendro_peg::Node* match_{}(dendro_peg::MatchState& s) {{\n{}}}\n",
                name, body_code
            ));
            let _ = rule_id;
        }

        // --- header file ---
        let namespace = match profile {
            CodegenProfile::DuckDb => "dendro_peg_generated",
            CodegenProfile::Sqlite => "dendro_peg_generated_sqlite",
        };
        let mut header = String::new();
        if profile == CodegenProfile::DuckDb {
            header.push_str(
                "// AUTO-GENERATED by dendro-peg-codegen (C++ backend). Do not edit.\n#pragma once\n\n#include <string>\n#include \"dendro_peg/runtime.hpp\"\n\nnamespace dendro_peg_generated {\n\ndendro_peg::ParseOutcome parse_sql(const std::string& sql);\nconst dendro_peg::GrammarSpec& grammar_spec();\n\n}  // namespace dendro_peg_generated\n",
            );
        } else {
            header.push_str(&format!(
                "// AUTO-GENERATED by dendro-peg-codegen (C++ backend, profile {}). Do not edit.\n#pragma once\n\n#include <string>\n#include \"dendro_peg/runtime.hpp\"\n\nnamespace {} {{\n\ndendro_peg::ParseOutcome parse_sql(const std::string& sql);\nconst dendro_peg::GrammarSpec& grammar_spec();\n\n}}  // namespace {}\n",
                profile.name(), namespace, namespace
            ));
        }

        // --- source file ---
        let mut out = String::new();
        out.push_str("// AUTO-GENERATED by dendro-peg-codegen (C++ backend) from the vendored\n");
        out.push_str("// DuckDB v2.0.1 PEG grammar. Do not edit; regenerate with scripts/regen.sh.\n");
        out.push_str("#include \"duckdb_peg_parser.hpp\"\n\n");
        out.push_str("#include <initializer_list>\n#include <vector>\n\n");
        out.push_str(&format!("namespace {} {{\n\n", namespace));
        out.push_str("using dendro_peg::AtomKind;\n");
        out.push_str("using dendro_peg::GrammarSpec;\n");
        out.push_str("using dendro_peg::LiteralEntry;\n");
        out.push_str("using dendro_peg::MatchState;\n");
        out.push_str("using dendro_peg::Node;\n");
        out.push_str("using dendro_peg::ParseOutcome;\n\n");

        out.push_str("enum RuleId : uint32_t {\n");
        for (idx, name) in rule_names.iter().enumerate() {
            out.push_str(&format!("    R_{} = {},\n", name, idx));
        }
        out.push_str(&format!("    R_COUNT = {},\n", rule_names.len()));
        out.push_str("};\n\n");

        out.push_str("static const LiteralEntry kLiterals[] = {\n");
        for entry in &loaded.literal_table.entries {
            out.push_str(&format!(
                "    {{{}, {}, {}, {}}},\n",
                cpp_escape_bytes(&entry.text),
                entry.text.len(),
                entry.info.id,
                entry.info.flags
            ));
        }
        out.push_str("};\n\n");

        out.push_str("static const char* const kRuleNames[] = {\n");
        for name in &rule_names {
            out.push_str(&format!("    {},\n", cpp_escape_bytes(name)));
        }
        out.push_str("};\n\n");

        out.push_str(&format!(
            "static const GrammarSpec kGrammarSpec = {{ kLiterals, {}, {}, kRuleNames, {} }};\n\n",
            loaded.literal_table.entries.len(),
            loaded.literal_table.max_literal_length,
            rule_names.len()
        ));

        for decl in &ctx.extra_decls {
            out.push_str(decl);
        }
        out.push('\n');

        for decl in &ctx.decls {
            out.push_str(decl);
        }
        out.push('\n');
        for def in &ctx.defs {
            out.push_str(def);
            out.push('\n');
        }

        out.push_str("const GrammarSpec& grammar_spec() { return kGrammarSpec; }\n\n");
        out.push_str("ParseOutcome parse_sql(const std::string& sql) {\n");
        if profile == CodegenProfile::DuckDb {
            out.push_str("    return dendro_peg::parse(kGrammarSpec, sql, &match_Program, \"duckdb-v2.0.1\");\n");
        } else {
            out.push_str("    return dendro_peg::parse_with_profile(kGrammarSpec, sql, &match_Program, \"duckdb-v2.0.1-sqlite\", dendro_peg::DialectProfile::SQLITE);\n");
        }
        out.push_str("}\n\n");
        out.push_str(&format!("}}  // namespace {}\n", namespace));

        Ok(vec![
            GeneratedFile {
                relative_path: "duckdb_peg_parser.hpp".to_string(),
                contents: header,
            },
            GeneratedFile {
                relative_path: "duckdb_peg_parser.cpp".to_string(),
                contents: out,
            },
            GeneratedFile {
                relative_path: "inlined_grammar.gram".to_string(),
                contents: loaded.combined_contents.clone(),
            },
        ])
    }
}

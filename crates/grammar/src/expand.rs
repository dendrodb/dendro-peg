//! Expands parameterized PEG rules (`List(D)`, `Parens(D)`) the same way
//! DuckDB's `MatcherFactory::CreateMatcher` instantiates them: the argument is
//! compiled in the caller's environment and bound to the callee's single
//! parameter.

use crate::grammar::{Expr, Grammar, GrammarError};
use std::collections::HashMap;

pub fn expand_rule(grammar: &Grammar, rule_name: &str) -> Result<Expr, GrammarError> {
    let rule = grammar
        .get(rule_name)
        .ok_or_else(|| GrammarError::new(format!("rule '{}' does not exist", rule_name)))?;
    if !rule.parameters.is_empty() {
        return Err(GrammarError::new(format!(
            "Parameter count mismatch (rule {} expected {} parameters but got 0)",
            rule_name,
            rule.parameters.len()
        )));
    }
    let env = HashMap::new();
    expand_expr(grammar, &rule.expr, &env, 0)
}

pub fn expand_expr(
    grammar: &Grammar,
    expr: &Expr,
    env: &HashMap<String, Expr>,
    depth: usize,
) -> Result<Expr, GrammarError> {
    if depth > 512 {
        return Err(GrammarError::new(
            "parameterized rule expansion exceeded depth limit",
        ));
    }
    match expr {
        Expr::Literal(text) => Ok(Expr::Literal(text.clone())),
        Expr::Regex(text) => Ok(Expr::Regex(text.clone())),
        Expr::Reference(name) => {
            if let Some(bound) = env.get(name) {
                return Ok(bound.clone());
            }
            if let Some(rule) = grammar.get(name) {
                if !rule.parameters.is_empty() {
                    return Err(GrammarError::new(format!(
                        "Parameter count mismatch (rule {} expected {} parameters but got 0)",
                        name,
                        rule.parameters.len()
                    )));
                }
            }
            Ok(Expr::Reference(name.clone()))
        }
        Expr::FunctionCall { name, arg } => {
            let rule = grammar.get(name).ok_or_else(|| {
                GrammarError::new(format!("rule '{}' does not exist", name))
            })?;
            if rule.parameters.len() > 1 {
                return Err(GrammarError::new(
                    "Only functions with a single parameter are supported",
                ));
            }
            if rule.parameters.len() != 1 {
                return Err(GrammarError::new(format!(
                    "Parameter count mismatch (rule {} expected {} parameters but got 1)",
                    name,
                    rule.parameters.len()
                )));
            }
            let arg_expr = expand_expr(grammar, arg, env, depth + 1)?;
            let mut new_env = HashMap::new();
            new_env.insert(rule.parameters[0].clone(), arg_expr);
            expand_expr(grammar, &rule.expr, &new_env, depth + 1)
        }
        Expr::Sequence(children) => {
            let mut expanded = Vec::with_capacity(children.len());
            for child in children {
                expanded.push(expand_expr(grammar, child, env, depth + 1)?);
            }
            Ok(Expr::Sequence(expanded))
        }
        Expr::Choice(children) => {
            let mut expanded = Vec::with_capacity(children.len());
            for child in children {
                expanded.push(expand_expr(grammar, child, env, depth + 1)?);
            }
            Ok(Expr::Choice(expanded))
        }
        Expr::Optional(inner) => Ok(Expr::Optional(Box::new(expand_expr(
            grammar,
            inner,
            env,
            depth + 1,
        )?))),
        Expr::Repeat(inner) => Ok(Expr::Repeat(Box::new(expand_expr(
            grammar,
            inner,
            env,
            depth + 1,
        )?))),
        Expr::OptionalRepeat(inner) => Ok(Expr::OptionalRepeat(Box::new(expand_expr(
            grammar,
            inner,
            env,
            depth + 1,
        )?))),
    }
}

/// Collects the names of all rules referenced by `expr` (excluding parameter
/// names, which are absent from expanded expressions).
pub fn expr_references(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::Reference(name) => out.push(name.clone()),
        Expr::Literal(_) | Expr::Regex(_) => {}
        Expr::FunctionCall { name, arg } => {
            out.push(name.clone());
            expr_references(arg, out);
        }
        Expr::Sequence(items) | Expr::Choice(items) => {
            for item in items {
                expr_references(item, out);
            }
        }
        Expr::Optional(inner) | Expr::Repeat(inner) | Expr::OptionalRepeat(inner) => {
            expr_references(inner, out)
        }
    }
}

/// Returns non-parameterized rules reachable from `root` in deterministic DFS
/// order.  `is_terminal_override` tells which rules are handled by terminal
/// matchers instead of their grammar body (DuckDB never compiles those bodies).
pub fn reachable_rules(
    grammar: &Grammar,
    root: &str,
    is_terminal_override: &dyn Fn(&str) -> bool,
) -> Result<Vec<(String, Expr)>, GrammarError> {
    let mut result = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    let mut stack = vec![root.to_string()];
    while let Some(name) = stack.pop() {
        if visited.contains(&name) {
            continue;
        }
        visited.insert(name.clone());
        let Some(rule) = grammar.get(&name) else {
            return Err(GrammarError::new(format!(
                "rule '{}' does not exist",
                name
            )));
        };
        if is_terminal_override(&name) {
            continue;
        }
        if !rule.parameters.is_empty() {
            return Err(GrammarError::new(format!(
                "Parameterized rule '{}' referenced without arguments",
                name
            )));
        }
        let expanded = expand_rule(grammar, &name)?;
        let mut refs = Vec::new();
        expr_references(&expanded, &mut refs);
        for reference in refs.into_iter().rev() {
            if !visited.contains(&reference) {
                stack.push(reference);
            }
        }
        result.push((name, expanded));
    }
    Ok(result)
}

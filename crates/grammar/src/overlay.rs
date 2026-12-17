//! Explicit grammar overlays for SQLite compatibility patches.
//!
//! Overlays are separate files under `grammar/overlays/` applied to the
//! pristine vendored DuckDB grammar after it is loaded.  Directives mirror the
//! structured operations of DuckDB's `GrammarChange` API so that every change
//! is auditable and the upstream vendor tree stays untouched (see
//! `docs/ADR-grammar-rule-compat.md`).
//!
//! Format (UTF-8 text, one directive per logical line; a trailing `\` joins
//! the next physical line, `#` starts a comment):
//!
//! - `add-rule <Name> <- <expression>`
//! - `replace-rule <Name> <- <expression>`
//! - `add-choice <Rule> <- <expression>` (append an ordered-choice alternative)
//! - `prepend-choice <Rule> <- <expression>` (prepend an ordered-choice alternative)
//! - `remove-choice <Rule> <- <expression>` (remove an exact alternative)
//! - `replace-choice <Rule> <- <old> => <new>` (replace an exact alternative)
//!
//! The loader applies directives in filename order, rejects duplicate/no-op
//! changes, then re-runs the full grammar validation, keyword map extraction
//! and literal table construction.

use crate::grammar::{parse_single_rule, Expr, Grammar, GrammarError};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct OverlayPatch {
    pub filename: String,
    pub grammar_text: String,
    pub directives: Vec<Directive>,
}

#[derive(Clone, Debug)]
pub enum Directive {
    AddRule(String),
    ReplaceRule(String),
    AddChoice { rule: String, choice: String },
    PrependChoice { rule: String, choice: String },
    RemoveChoice { rule: String, choice: String },
    ReplaceChoice { rule: String, old_choice: String, new_choice: String },
}

pub fn load_overlays(dir: &Path) -> Result<Vec<OverlayPatch>, GrammarError> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| GrammarError::new(format!("failed to read overlay dir {}: {}", dir.display(), e)))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    let mut patches = Vec::new();
    for path in paths {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        if name == "README.md" || name.starts_with('.') {
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("overlay") {
            continue;
        }
        let text = fs::read_to_string(&path)
            .map_err(|e| GrammarError::new(format!("failed to read {}: {}", path.display(), e)))?;
        let directives = parse_overlay(&name, &text)?;
        let grammar_text = text
            .lines()
            .map(|line| format!("# overlay {}: {}", name, line))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        patches.push(OverlayPatch {
            filename: name,
            grammar_text,
            directives,
        });
    }
    Ok(patches)
}

fn parse_overlay(filename: &str, text: &str) -> Result<Vec<Directive>, GrammarError> {
    let mut directives = Vec::new();
    let mut logical = String::new();
    for (lineno, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if logical.is_empty() && (line.is_empty() || line.starts_with('#')) {
            continue;
        }
        let trimmed_comment = strip_comment(line);
        if let Some(rest) = trimmed_comment.strip_suffix('\\') {
            logical.push_str(rest.trim_end());
            logical.push(' ');
            continue;
        }
        logical.push_str(trimmed_comment.trim());
        let stmt = logical.trim().to_string();
        logical.clear();
        if stmt.is_empty() {
            continue;
        }
        let directive = parse_directive(&stmt).map_err(|e| {
            GrammarError::new(format!(
                "{}:{}: {} (while parsing overlay directive '{}')",
                filename,
                lineno + 1,
                e.message,
                stmt
            ))
        })?;
        directives.push(directive);
    }
    if !logical.trim().is_empty() {
        return Err(GrammarError::new(format!(
            "{}: dangling line continuation in overlay",
            filename
        )));
    }
    Ok(directives)
}

fn strip_comment(line: &str) -> &str {
    // '#' outside of single-quoted literals starts a comment.
    let bytes = line.as_bytes();
    let mut in_quote = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_quote => i += 1,
            b'\'' => in_quote = !in_quote,
            b'#' if !in_quote => return &line[..i],
            _ => {}
        }
        i += 1;
    }
    line
}

fn split_arrow(stmt: &str) -> Option<(&str, &str)> {
    let mut in_quote = false;
    let bytes = stmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_quote => i += 1,
            b'\'' => in_quote = !in_quote,
            b'<' if !in_quote && i + 1 < bytes.len() && bytes[i + 1] == b'-' => {
                return Some((stmt[..i].trim(), stmt[i + 2..].trim()))
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Splits `<rule> <lhs> => <rhs>` on a top-level `=>` outside quotes.
fn split_fat_arrow(stmt: &str) -> Option<(&str, &str)> {
    let bytes = stmt.as_bytes();
    let mut in_quote = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_quote => i += 1,
            b'\'' => in_quote = !in_quote,
            b'=' if !in_quote && i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                return Some((stmt[..i].trim(), stmt[i + 2..].trim()))
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn parse_directive(stmt: &str) -> Result<Directive, GrammarError> {
    if let Some(rest) = stmt.strip_prefix("add-rule ") {
        return Ok(Directive::AddRule(rest.trim().to_string()));
    }
    if let Some(rest) = stmt.strip_prefix("replace-rule ") {
        return Ok(Directive::ReplaceRule(rest.trim().to_string()));
    }
    for (keyword, ctor) in [
        ("add-choice ", 0u8),
        ("prepend-choice ", 1u8),
        ("remove-choice ", 2u8),
    ] {
        if let Some(rest) = stmt.strip_prefix(keyword) {
            let (rule, choice) = split_arrow(rest).ok_or_else(|| {
                GrammarError::new("expected '<rule> <- <expression>'")
            })?;
            if rule.is_empty() || rule.contains(char::is_whitespace) {
                return Err(GrammarError::new("expected a single rule name"));
            }
            if choice.is_empty() {
                return Err(GrammarError::new("empty choice expression"));
            }
            return Ok(match ctor {
                0 => Directive::AddChoice {
                    rule: rule.to_string(),
                    choice: choice.to_string(),
                },
                1 => Directive::PrependChoice {
                    rule: rule.to_string(),
                    choice: choice.to_string(),
                },
                _ => Directive::RemoveChoice {
                    rule: rule.to_string(),
                    choice: choice.to_string(),
                },
            });
        }
    }
    if let Some(rest) = stmt.strip_prefix("replace-choice ") {
        let (rule, body) = rest
            .split_once(|c: char| c.is_whitespace())
            .ok_or_else(|| GrammarError::new("expected '<rule> <- <old> => <new>'"))?;
        let (rule_part, body) = {
            // allow whitespace before '<-'
            let trimmed = rule.trim();
            let rest = body.trim_start();
            if let Some(rest) = rest.strip_prefix("<-") {
                (trimmed, rest.trim())
            } else {
                let (r, c) = split_arrow(rest).ok_or_else(|| {
                    GrammarError::new("expected '<rule> <- <old> => <new>'")
                })?;
                return finish_replace_choice(r, c);
            }
        };
        if rule_part.is_empty() {
            return Err(GrammarError::new("empty rule name"));
        }
        return finish_replace_choice(rule_part, body);
    }
    Err(GrammarError::new("unknown overlay directive"))
}

fn finish_replace_choice(rule: &str, body: &str) -> Result<Directive, GrammarError> {
    if rule.contains(char::is_whitespace) {
        return Err(GrammarError::new("expected a single rule name"));
    }
    let (old_choice, new_choice) = split_fat_arrow(body).ok_or_else(|| {
        GrammarError::new("expected '<rule> <- <old> => <new>'")
    })?;
    if old_choice.is_empty() || new_choice.is_empty() {
        return Err(GrammarError::new("empty choice expression"));
    }
    Ok(Directive::ReplaceChoice {
        rule: rule.to_string(),
        old_choice: old_choice.to_string(),
        new_choice: new_choice.to_string(),
    })
}

fn parse_expr_fragment(fragment: &str) -> Result<Expr, GrammarError> {
    // Wrap in a synthetic rule to reuse the exact PEG expression parser.
    let rule = parse_single_rule(&format!("OverlayExpr <- {}\n", fragment))?;
    Ok(rule.expr)
}

fn ensure_rule_exists<'a>(grammar: &'a mut Grammar, name: &str) -> Result<&'a mut crate::grammar::Rule, GrammarError> {
    grammar
        .get_mut(name)
        .ok_or_else(|| GrammarError::new(format!("overlay references missing rule '{}'", name)))
}

pub fn apply_overlay(grammar: &mut Grammar, patch: &OverlayPatch) -> Result<(), GrammarError> {
    for directive in &patch.directives {
        match directive {
            Directive::AddRule(def) => {
                let rule = parse_single_rule(&format!("{}\n", def))?;
                grammar.add_rule(rule).map_err(|e| {
                    GrammarError::new(format!("overlay {}: {}", patch.filename, e.message))
                })?;
            }
            Directive::ReplaceRule(def) => {
                let rule = parse_single_rule(&format!("{}\n", def))?;
                if !grammar.contains(&rule.name) {
                    return Err(GrammarError::new(format!(
                        "overlay {}: replace-rule target '{}' does not exist",
                        patch.filename, rule.name
                    )));
                }
                grammar.replace_rule(rule)?;
            }
            Directive::AddChoice { rule, choice } => {
                let new_expr = parse_expr_fragment(choice)?;
                let target = ensure_rule_exists(grammar, rule)?;
                match &mut target.expr {
                    Expr::Choice(children) => children.push(new_expr),
                    _ => {
                        let old = target.expr.clone();
                        target.expr = Expr::Choice(vec![old, new_expr]);
                    }
                }
            }
            Directive::PrependChoice { rule, choice } => {
                let new_expr = parse_expr_fragment(choice)?;
                let target = ensure_rule_exists(grammar, rule)?;
                match &mut target.expr {
                    Expr::Choice(children) => children.insert(0, new_expr),
                    _ => {
                        let old = target.expr.clone();
                        target.expr = Expr::Choice(vec![new_expr, old]);
                    }
                }
            }
            Directive::RemoveChoice { rule, choice } => {
                let old_expr = parse_expr_fragment(choice)?;
                let target = ensure_rule_exists(grammar, rule)?;
                let Expr::Choice(children) = &mut target.expr else {
                    return Err(GrammarError::new(format!(
                        "overlay {}: rule '{}' is not a choice",
                        patch.filename, rule
                    )));
                };
                let before = children.len();
                children.retain(|child| child != &old_expr);
                if children.len() == before {
                    return Err(GrammarError::new(format!(
                        "overlay {}: remove-choice did not match in rule '{}'",
                        patch.filename, rule
                    )));
                }
                if children.len() == 1 {
                    let only = children.pop().unwrap();
                    target.expr = only;
                } else if children.is_empty() {
                    return Err(GrammarError::new(format!(
                        "overlay {}: remove-choice emptied rule '{}'",
                        patch.filename, rule
                    )));
                }
            }
            Directive::ReplaceChoice {
                rule,
                old_choice,
                new_choice,
            } => {
                let old_expr = parse_expr_fragment(old_choice)?;
                let new_expr = parse_expr_fragment(new_choice)?;
                let target = ensure_rule_exists(grammar, rule)?;
                let Expr::Choice(children) = &mut target.expr else {
                    return Err(GrammarError::new(format!(
                        "overlay {}: rule '{}' is not a choice",
                        patch.filename, rule
                    )));
                };
                let mut replaced = 0;
                for child in children.iter_mut() {
                    if child == &old_expr {
                        *child = new_expr.clone();
                        replaced += 1;
                    }
                }
                if replaced == 0 {
                    return Err(GrammarError::new(format!(
                        "overlay {}: replace-choice did not match in rule '{}'",
                        patch.filename, rule
                    )));
                }
            }
        }
    }
    Ok(())
}

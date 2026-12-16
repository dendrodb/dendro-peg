//! Loads a vendored DuckDB PEG grammar tree, combines it in the exact order and
//! format of DuckDB's `scripts/parser/inline_grammar.py`, parses it with the
//! ported PEG grammar parser, and performs the same validations (duplicate
//! rules, undefined references, unused rule warnings, keyword validation).

use crate::grammar::{parse_peg_rules, Expr, Grammar, GrammarError, Rule};
use crate::keyword::{KeywordMaps, LiteralTable};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

pub const IMPLICIT_RULES: [&str; 2] = ["%whitespace", "EndOfInput"];

const FILENAME_TO_CATEGORY: [(&str, &str); 6] = [
    ("reserved_keyword.list", "RESERVED_KEYWORD"),
    ("unreserved_keyword.list", "UNRESERVED_KEYWORD"),
    ("column_name_keyword.list", "COL_NAME_KEYWORD"),
    ("func_name_keyword.list", "TYPE_FUNC_NAME_KEYWORD"),
    ("type_name_keyword.list", "TYPE_FUNC_NAME_KEYWORD"),
    ("bare_label_keyword.list", "BARE_LABEL_KEYWORD"),
];

#[derive(Clone, Debug)]
pub struct LoadedGrammar {
    pub grammar: Grammar,
    pub keyword_maps: KeywordMaps,
    pub literal_table: LiteralTable,
    /// Byte-for-byte equivalent of `inlined_grammar.gram` produced by
    /// `inline_grammar.py --grammar-file` for this vendor tree.
    pub combined_contents: String,
    pub warnings: Vec<String>,
}

fn filename_to_upper_camel(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    stem.split('_')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn sorted_entries(dir: &Path) -> Result<Vec<PathBuf>, GrammarError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| GrammarError::new(format!("failed to read {}: {}", dir.display(), e)))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    Ok(entries)
}

fn read_to_string(path: &Path) -> Result<String, GrammarError> {
    fs::read_to_string(path)
        .map_err(|e| GrammarError::new(format!("failed to read {}: {}", path.display(), e)))
}

fn load_keywords(path: &Path) -> Result<Vec<String>, GrammarError> {
    let content = read_to_string(path)?;
    Ok(content
        .lines()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(|line| line.to_ascii_lowercase())
        .collect())
}

/// Port of the keyword-category validation in `inline_grammar.py::load_all_rules`.
fn validate_keyword_files(keywords_dir: &Path) -> Result<(), GrammarError> {
    let mut keyword_sets: HashMap<&str, BTreeSet<String>> = HashMap::new();
    let mut reserved_set: BTreeSet<String> = BTreeSet::new();
    let mut unreserved_set: BTreeSet<String> = BTreeSet::new();

    for filepath in sorted_entries(keywords_dir)? {
        let filename = filepath.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let Some((_, category)) = FILENAME_TO_CATEGORY
            .iter()
            .find(|(name, _)| *name == filename)
        else {
            continue;
        };
        let keywords = load_keywords(&filepath)?;
        for kw in keywords {
            if *category == "RESERVED_KEYWORD" {
                if reserved_set.contains(&kw) || unreserved_set.contains(&kw) {
                    return Err(GrammarError::new(format!(
                        "Keyword '{}' has conflicting RESERVED/UNRESERVED categories",
                        kw
                    )));
                }
                reserved_set.insert(kw.clone());
            } else if *category == "UNRESERVED_KEYWORD" {
                if reserved_set.contains(&kw) || unreserved_set.contains(&kw) {
                    return Err(GrammarError::new(format!(
                        "Keyword '{}' has conflicting RESERVED/UNRESERVED categories",
                        kw
                    )));
                }
                unreserved_set.insert(kw.clone());
            }
            keyword_sets.entry(category).or_default().insert(kw.clone());
            if filename == "type_name_keyword.list" {
                keyword_sets
                    .entry("TYPE_NAME_KEYWORD")
                    .or_default()
                    .insert(kw);
            }
        }
    }

    let unreserved = keyword_sets
        .get("UNRESERVED_KEYWORD")
        .cloned()
        .unwrap_or_default();
    let colname = keyword_sets
        .get("COL_NAME_KEYWORD")
        .cloned()
        .unwrap_or_default();
    let bare_label = keyword_sets
        .get("BARE_LABEL_KEYWORD")
        .cloned()
        .unwrap_or_default();
    for kw in &bare_label {
        if !unreserved.contains(kw) && !colname.contains(kw) {
            return Err(GrammarError::new(format!(
                "Bare label keyword '{}' is not an unreserved or column-name keyword",
                kw
            )));
        }
    }
    Ok(())
}

/// Builds the combined grammar text exactly like `inline_grammar.py`.
fn build_combined_contents(root: &Path) -> Result<String, GrammarError> {
    let statements_dir = root.join("statements");
    let keywords_dir = root.join("keywords");

    validate_keyword_files(&keywords_dir)?;

    let mut contents = String::new();
    let common_path = statements_dir.join("common.gram");
    contents.push_str(&read_to_string(&common_path)?);
    contents.push('\n');

    for filepath in sorted_entries(&keywords_dir)? {
        if filepath.extension().and_then(|s| s.to_str()) != Some("list") {
            continue;
        }
        let rule_name = filename_to_upper_camel(&filepath);
        let lines: Vec<String> = read_to_string(&filepath)?
            .lines()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .map(|line| format!("'{}'", line))
            .collect();
        contents.push_str(&format!("{} <- {}\n", rule_name, lines.join(" /\n")));
    }

    for filepath in sorted_entries(&statements_dir)? {
        if filepath.extension().and_then(|s| s.to_str()) != Some("gram") {
            if !filepath.is_dir() {
                return Err(GrammarError::new(format!(
                    "File {} does not end with .gram",
                    filepath
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("?")
                )));
            }
            continue;
        }
        if filepath.file_name().and_then(|s| s.to_str()) != Some("common.gram") {
            contents.push_str(&read_to_string(&filepath)?);
            contents.push('\n');
        }
    }
    Ok(contents)
}

/// Collects all rule references (REFERENCES and FUNCTION_CALL names) like
/// `PEGGrammarRule::references()`.
pub fn rule_references(expr: &Expr) -> Vec<String> {
    let mut refs = Vec::new();
    collect_references(expr, &mut refs);
    refs
}

fn collect_references(expr: &Expr, refs: &mut Vec<String>) {
    match expr {
        Expr::Reference(name) => refs.push(name.clone()),
        Expr::FunctionCall { name, arg } => {
            refs.push(name.clone());
            collect_references(arg, refs);
        }
        Expr::Literal(_) | Expr::Regex(_) => {}
        Expr::Sequence(items) | Expr::Choice(items) => {
            for item in items {
                collect_references(item, refs);
            }
        }
        Expr::Optional(inner) | Expr::Repeat(inner) | Expr::OptionalRepeat(inner) => {
            collect_references(inner, refs);
        }
    }
}

pub fn check_unused_rules(grammar: &Grammar) -> Vec<String> {
    let mut reachable: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = vec!["Statement".to_string()];
    while let Some(rule_name) = stack.pop() {
        if reachable.contains(&rule_name) {
            continue;
        }
        let Some(rule) = grammar.get(&rule_name) else {
            continue;
        };
        reachable.insert(rule_name);
        for reference in rule_references(&rule.expr) {
            if !reachable.contains(&reference) {
                stack.push(reference);
            }
        }
    }
    let mut warnings = Vec::new();
    for rule in &grammar.rules {
        if reachable.contains(&rule.name)
            || IMPLICIT_RULES.contains(&rule.name.as_str())
        {
            continue;
        }
        warnings.push(format!("Warning: unused rule '{}'", rule.name));
    }
    warnings.sort();
    warnings
}

pub fn check_undefined_rules(grammar: &Grammar) -> Result<(), GrammarError> {
    for rule in &grammar.rules {
        for reference in rule_references(&rule.expr) {
            if rule.parameters.iter().any(|p| p == &reference) {
                continue;
            }
            if IMPLICIT_RULES.contains(&reference.as_str()) {
                continue;
            }
            if !grammar.contains(&reference) {
                return Err(GrammarError::new(format!(
                    "Error: rule '{}' references undefined rule '{}'",
                    rule.name, reference
                )));
            }
        }
    }
    Ok(())
}

pub fn load_vendor(root: &Path) -> Result<LoadedGrammar, GrammarError> {
    let combined_contents = build_combined_contents(root)?;
    let rules = parse_peg_rules(&combined_contents)?;
    let mut grammar = Grammar::new();
    for rule in rules {
        grammar.add_rule(rule)?;
    }
    let warnings = check_unused_rules(&grammar);
    check_undefined_rules(&grammar)?;
    let keyword_maps = KeywordMaps::from_grammar(&grammar)?;
    let literal_table = LiteralTable::build(&grammar, &keyword_maps)?;
    Ok(LoadedGrammar {
        grammar,
        keyword_maps,
        literal_table,
        combined_contents,
        warnings,
    })
}

/// Loads a vendor tree then applies explicit overlay files from one or more
/// overlay directories.  Overlay files are applied in filename order (stable
/// across directories); the pristine vendor grammar remains untouched.
pub fn load_vendor_with_overlay_dirs(
    vendor_root: &Path,
    overlay_dirs: &[PathBuf],
) -> Result<LoadedGrammar, GrammarError> {
    let base = load_vendor(vendor_root)?;
    let mut patches: Vec<crate::overlay::OverlayPatch> = Vec::new();
    for dir in overlay_dirs {
        if !dir.exists() {
            continue;
        }
        patches.extend(crate::overlay::load_overlays(dir)?);
    }
    if patches.is_empty() {
        return Ok(base);
    }
    patches.sort_by(|a, b| a.filename.cmp(&b.filename));
    let mut grammar = base.grammar.clone();
    let mut combined = base.combined_contents.clone();
    for patch in patches {
        combined.push_str(&patch.grammar_text);
        if !combined.ends_with('\n') {
            combined.push('\n');
        }
        crate::overlay::apply_overlay(&mut grammar, &patch)?;
    }
    let warnings = check_unused_rules(&grammar);
    check_undefined_rules(&grammar)?;
    let keyword_maps = KeywordMaps::from_grammar(&grammar)?;
    let literal_table = LiteralTable::build(&grammar, &keyword_maps)?;
    Ok(LoadedGrammar {
        grammar,
        keyword_maps,
        literal_table,
        combined_contents: combined,
        warnings,
    })
}

/// Convenience wrapper for a single optional overlay directory.
pub fn load_vendor_with_overlays(
    vendor_root: &Path,
    overlay_dir: Option<&Path>,
) -> Result<LoadedGrammar, GrammarError> {
    match overlay_dir {
        Some(dir) => load_vendor_with_overlay_dirs(vendor_root, &[dir.to_path_buf()]),
        None => load_vendor(vendor_root),
    }
}

#[allow(dead_code)]
fn _assert_rule_type(_: &Rule) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn vendor_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../grammar/duckdb-v2.0.1")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn loads_vendor_grammar_without_errors() {
        let loaded = load_vendor(&vendor_dir()).unwrap();
        assert!(loaded.grammar.contains("Program"));
        assert!(loaded.grammar.contains("TopLevelStatement"));
        assert!(loaded.grammar.contains("Statement"));
        assert!(loaded.grammar.contains("List"));
        assert!(loaded.grammar.contains("Parens"));
        // Common grammar's List/Parens macros have single parameters.
        assert_eq!(loaded.grammar.get("List").unwrap().parameters, vec!["D"]);
        assert_eq!(loaded.grammar.get("Parens").unwrap().parameters, vec!["D"]);
        // Unused-rule warnings mirror inline_grammar.py: non-fatal, and
        // implicit rules (%whitespace / EndOfInput) are excluded.
        assert!(loaded
            .warnings
            .iter()
            .all(|w| w.starts_with("Warning: unused rule '")));
        assert!(!loaded.warnings.iter().any(|w| w.contains("%whitespace")));
    }

    #[test]
    fn undefined_reference_is_rejected() {
        let grammar = Grammar::new();
        // simulate a tiny rule set via parse
        let mut g = grammar;
        for rule in parse_peg_rules("A <- Missing\n").unwrap() {
            g.add_rule(rule).unwrap();
        }
        let err = check_undefined_rules(&g).unwrap_err();
        assert!(err.message.contains("undefined rule 'Missing'"));
    }

    #[test]
    fn keyword_conflict_is_rejected() {
        let dir = std::env::temp_dir().join(format!(
            "dendro-peg-keyword-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("statements")).unwrap();
        fs::create_dir_all(dir.join("keywords")).unwrap();
        fs::write(dir.join("statements/common.gram"), "Statement <- 'X'\n").unwrap();
        fs::write(dir.join("keywords/reserved_keyword.list"), "foo\n").unwrap();
        fs::write(dir.join("keywords/unreserved_keyword.list"), "foo\n").unwrap();
        let err = build_combined_contents(&dir).unwrap_err();
        assert!(err.message.contains("conflicting RESERVED/UNRESERVED"));
        let _ = fs::remove_dir_all(&dir);
    }
}

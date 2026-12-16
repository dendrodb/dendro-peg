// PEG parse engine entry point and parse-tree helpers.

#include "dendro_peg/runtime.hpp"

#include <deque>
#include <unordered_map>
#include <unordered_set>

namespace dendro_peg {

namespace {

bool is_rule_node(const Node* node, NodeKind kind) { return node && node->kind == kind; }

void collect_rules_dfs(const Node* node, uint32_t rule_id,
                       std::unordered_set<const Node*>& visited,
                       std::vector<const Node*>& out) {
    if (!node) return;
    if (!visited.insert(node).second) return;
    if (node->kind == NodeKind::RULE && node->rule_id == rule_id) {
        out.push_back(node);
    }
    for (const Node* child : node->children) {
        collect_rules_dfs(child, rule_id, visited, out);
    }
}

}  // namespace

const Node* MatchState::flat_child(const Node* rule_or_expr) {
    if (!rule_or_expr) return nullptr;
    if (rule_or_expr->children.empty()) return nullptr;
    return rule_or_expr->children.front();
}

ParseOutcome parse(const GrammarSpec& spec, const std::string& sql, RootMatcher root,
                   const char* grammar_name) {
    return parse_with_profile(spec, sql, root, grammar_name, DialectProfile::DUCKDB);
}

ParseOutcome parse_with_profile(const GrammarSpec& spec, const std::string& sql,
                                RootMatcher root, const char* /*grammar_name*/,
                                DialectProfile profile) {
    try {
        std::string normalized = normalize_sql(sql);
        std::vector<Token> tokens = tokenize_sql_with_profile(normalized, spec, profile);
        std::deque<Node> pool;
        std::unordered_map<uint64_t, MemoResult> memo;
        memo.reserve(256);
        MatchState state(spec, tokens, pool, memo, profile);
        Node* root_node = root(state);
        if (!root_node || state.pos != tokens.size()) {
            return ParseOutcome{false, true, "syntax error"};
        }
        std::string semantic_error;
        if (!validate_semantics_with_profile(spec, tokens, root_node, semantic_error,
                                             profile)) {
            return ParseOutcome{false, true, semantic_error};
        }
        return ParseOutcome{true, false, ""};
    } catch (const ParseError& e) {
        return ParseOutcome{false, e.syntax_error, e.what()};
    } catch (const std::exception& e) {
        return ParseOutcome{false, true, e.what()};
    }
}

const Token* node_first_token(const Node* node, const std::vector<Token>& tokens) {
    if (!node || node->begin_tok >= tokens.size()) return nullptr;
    return &tokens[node->begin_tok];
}

std::string node_text_span(const Node* node, const std::vector<Token>& tokens) {
    if (!node) return std::string();
    std::string out;
    size_t begin = node->begin_tok;
    size_t end = node->end_tok;
    if (end > tokens.size()) end = tokens.size();
    for (size_t i = begin; i < end; ++i) {
        if (!out.empty()) out.push_back(' ');
        out += tokens[i].text;
    }
    return out;
}

std::vector<const Node*> collect_rule_nodes(const Node* node, uint32_t rule_id) {
    std::vector<const Node*> result;
    std::unordered_set<const Node*> visited;
    collect_rules_dfs(node, rule_id, visited, result);
    return result;
}

const Node* find_first_rule(const Node* node, uint32_t rule_id) {
    std::vector<const Node*> result = collect_rule_nodes(node, rule_id);
    return result.empty() ? nullptr : result.front();
}

uint32_t find_rule_id(const GrammarSpec& spec, const char* name) {
    for (size_t i = 0; i < spec.rule_count; ++i) {
        const char* rule_name = spec.rule_names[i];
        if (rule_name && std::string(rule_name) == name) {
            return static_cast<uint32_t>(i);
        }
    }
    return 0xFFFFFFFFu;
}

}  // namespace dendro_peg

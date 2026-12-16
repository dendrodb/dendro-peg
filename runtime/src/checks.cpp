// Parser-stage semantic validations mirroring DuckDB v2.0.1 PEGTransformer
// ParserExceptions that are observable as "Parser Error" in the CLI.
//
// These run only after the generated PEG grammar matcher accepted the token
// stream.  The grammar recognition itself is entirely generated from the
// vendored .gram files; this layer ports the specific checks that DuckDB's
// PEGTransformer performs while transforming the parse tree (ColumnDefinition
// type check, INSERT ON CONFLICT conflict, FK actions, duplicate CTE names,
// parameter numbering, window definitions/references, qualified UPDATE SET
// targets, DISTINCT/ALL argument presence).
//
// DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

#include "dendro_peg/runtime.hpp"

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <set>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace dendro_peg {

namespace {

namespace {

struct CachedRuleIds {
    const GrammarSpec* spec = nullptr;
    std::unordered_map<std::string, uint32_t> by_name;
};

uint32_t cached_rule_id(const GrammarSpec& spec, const char* name) {
    static thread_local CachedRuleIds cache;
    if (cache.spec != &spec) {
        cache.spec = &spec;
        cache.by_name.clear();
        for (size_t i = 0; i < spec.rule_count; ++i) {
            if (spec.rule_names[i]) {
                cache.by_name.emplace(spec.rule_names[i], static_cast<uint32_t>(i));
            }
        }
    }
    auto it = cache.by_name.find(name);
    return it == cache.by_name.end() ? 0xFFFFFFFFu : it->second;
}

}  // namespace

inline char ascii_lower(char c) {
    if (c >= 'A' && c <= 'Z') return static_cast<char>(c + ('a' - 'A'));
    return c;
}

std::string lower_ascii(const std::string& s) {
    std::string out = s;
    for (auto& c : out) c = ascii_lower(c);
    return out;
}

const Node* rule_body(const Node* rule) {
    if (!rule || rule->kind != NodeKind::RULE || rule->children.empty()) return nullptr;
    return rule->children.front();
}

// Returns the direct elements of a rule whose body is a sequence; if the body
// is a single expression it is returned as a one-element list.
std::vector<const Node*> rule_body_elements(const Node* rule) {
    const Node* body = rule_body(rule);
    if (!body) return {};
    if (body->kind == NodeKind::SEQUENCE) {
        return std::vector<const Node*>(body->children.begin(), body->children.end());
    }
    return {body};
}

const Node* optional_inner(const Node* node) {
    if (!node) return nullptr;
    if (node->kind == NodeKind::OPTIONAL) {
        return node->children.empty() ? nullptr : node->children.front();
    }
    return nullptr;
}

const Node* unwrap_optional(const Node* node) {
    if (!node) return nullptr;
    if (node->kind == NodeKind::OPTIONAL) {
        return node->children.empty() ? nullptr : node->children.front();
    }
    return node;
}

bool is_rule(const Node* node, uint32_t id) {
    return node && node->kind == NodeKind::RULE && node->rule_id == id;
}

bool is_rule_any(const Node* node, const std::vector<uint32_t>& ids) {
    if (!node || node->kind != NodeKind::RULE) return false;
    return std::find(ids.begin(), ids.end(), node->rule_id) != ids.end();
}

std::string normalize_identifier_text(const std::string& raw) {
    std::string text = raw;
    if (text.size() >= 2 && text.front() == '[' && text.back() == ']') {
        text = text.substr(1, text.size() - 2);
    } else if (text.size() >= 2) {
        char q = text.front();
        if ((q == '"' || q == '`' || q == '\'') && text.back() == q) {
            std::string inner = text.substr(1, text.size() - 2);
            std::string out;
            out.reserve(inner.size());
            for (size_t i = 0; i < inner.size(); ++i) {
                if (inner[i] == q && i + 1 < inner.size() && inner[i + 1] == q) {
                    out.push_back(q);
                    ++i;
                } else {
                    out.push_back(inner[i]);
                }
            }
            text = std::move(out);
        }
    }
    return lower_ascii(text);
}

std::string token_text_at(const std::vector<Token>& tokens, size_t index) {
    if (index >= tokens.size()) return std::string();
    return tokens[index].text;
}

std::string first_text_of_node(const Node* node, const std::vector<Token>& tokens) {
    if (!node || node->begin_tok >= tokens.size()) return std::string();
    return tokens[node->begin_tok].text;
}

// Normalize the identifier represented by a rule node.  For rules whose span
// includes punctuation (ParensIdentifier) find the inner Identifier rule first.
std::string identifier_from_node(const Node* node, const std::vector<Token>& tokens,
                                 uint32_t id_identifier) {
    if (!node) return std::string();
    const Node* id_node = nullptr;
    if (is_rule(node, id_identifier)) {
        id_node = node;
    } else {
        std::vector<const Node*> ids = collect_rule_nodes(node, id_identifier);
        if (!ids.empty()) {
            id_node = ids.front();
        }
    }
    if (id_node && id_node->begin_tok < tokens.size()) {
        return normalize_identifier_text(tokens[id_node->begin_tok].text);
    }
    if (node->begin_tok < tokens.size()) {
        return normalize_identifier_text(tokens[node->begin_tok].text);
    }
    return std::string();
}

std::string body_child_text(const Node* rule, size_t index,
                            const std::vector<Token>& tokens) {
    auto elements = rule_body_elements(rule);
    if (index >= elements.size()) return std::string();
    return first_text_of_node(elements[index], tokens);
}

bool parse_parameter_number(const std::string& text, int64_t& value) {
    if (text.empty()) return false;
    bool has_digit = false;
    bool prev_digit = false;
    uint64_t acc = 0;
    for (char c : text) {
        if (c >= '0' && c <= '9') {
            uint64_t digit = static_cast<uint64_t>(c - '0');
            if (acc > (static_cast<uint64_t>(INT64_MAX) - digit) / 10) {
                return false;
            }
            acc = acc * 10 + digit;
            has_digit = true;
            prev_digit = true;
        } else if (c == '_' && prev_digit) {
            prev_digit = false;
        } else {
            return false;
        }
    }
    if (!has_digit || !prev_digit) return false;
    value = static_cast<int64_t>(acc);
    return true;
}

struct Checker {
    const GrammarSpec& spec;
    DialectProfile profile = DialectProfile::DUCKDB;
    const std::vector<Token>& tokens;
    std::string error;

    uint32_t id_ColumnDefinition = 0xFFFFFFFFu;
    uint32_t id_Type = 0xFFFFFFFFu;
    uint32_t id_GeneratedColumn = 0xFFFFFFFFu;
    uint32_t id_InsertStatement = 0xFFFFFFFFu;
    uint32_t id_OrAction = 0xFFFFFFFFu;
    uint32_t id_OnConflictClause = 0xFFFFFFFFu;
    uint32_t id_InsertColumnList = 0xFFFFFFFFu;
    uint32_t id_OverridingClause = 0xFFFFFFFFu;
    uint32_t id_InsertValues = 0xFFFFFFFFu;
    uint32_t id_DefaultValues = 0xFFFFFFFFu;
    uint32_t id_CascadeKeyAction = 0xFFFFFFFFu;
    uint32_t id_SetNullKeyAction = 0xFFFFFFFFu;
    uint32_t id_SetDefaultKeyAction = 0xFFFFFFFFu;
    uint32_t id_WithClause = 0xFFFFFFFFu;
    uint32_t id_WithStatement = 0xFFFFFFFFu;
    uint32_t id_ColIdOrString = 0xFFFFFFFFu;
    uint32_t id_QuestionMarkNumberedParameter = 0xFFFFFFFFu;
    uint32_t id_NumberedParameter = 0xFFFFFFFFu;
    uint32_t id_FunctionExpressionArgumentList = 0xFFFFFFFFu;
    uint32_t id_FunctionArgumentList = 0xFFFFFFFFu;
    uint32_t id_DistinctOrAll = 0xFFFFFFFFu;
    uint32_t id_DistinctKeyword = 0xFFFFFFFFu;
    uint32_t id_AllKeyword = 0xFFFFFFFFu;
    uint32_t id_UpdateSetColumnTarget = 0xFFFFFFFFu;
    uint32_t id_DotIdentifier = 0xFFFFFFFFu;
    uint32_t id_SimpleSelect = 0xFFFFFFFFu;
    uint32_t id_WindowClause = 0xFFFFFFFFu;
    uint32_t id_WindowDefinition = 0xFFFFFFFFu;
    uint32_t id_WindowFrameDefinition = 0xFFFFFFFFu;
    uint32_t id_OverClause = 0xFFFFFFFFu;
    uint32_t id_IdentifierWindowFrame = 0xFFFFFFFFu;
    uint32_t id_ParensIdentifier = 0xFFFFFFFFu;
    uint32_t id_BaseWindowName = 0xFFFFFFFFu;
    uint32_t id_WindowFrameContents = 0xFFFFFFFFu;
    uint32_t id_WindowPartition = 0xFFFFFFFFu;
    uint32_t id_OrderByClause = 0xFFFFFFFFu;
    uint32_t id_FrameClause = 0xFFFFFFFFu;
    uint32_t id_Framing = 0xFFFFFFFFu;
    uint32_t id_FrameExtent = 0xFFFFFFFFu;
    uint32_t id_BetweenFrameExtent = 0xFFFFFFFFu;
    uint32_t id_SingleFrameExtent = 0xFFFFFFFFu;
    uint32_t id_FrameBound = 0xFFFFFFFFu;
    uint32_t id_FrameUnbounded = 0xFFFFFFFFu;
    uint32_t id_FrameCurrentRow = 0xFFFFFFFFu;
    uint32_t id_FrameExpression = 0xFFFFFFFFu;
    uint32_t id_WindowFrameNameContents = 0xFFFFFFFFu;
    uint32_t id_WindowFrameNameContentsParens = 0xFFFFFFFFu;
    uint32_t id_WindowFrameContentsParens = 0xFFFFFFFFu;
    uint32_t id_Identifier = 0xFFFFFFFFu;
    uint32_t id_SelectClause = 0xFFFFFFFFu;
    uint32_t id_TargetList = 0xFFFFFFFFu;
    uint32_t id_DistinctClause = 0xFFFFFFFFu;
    uint32_t id_ExpressionStatement = 0xFFFFFFFFu;
    uint32_t id_ExpressionAlias = 0xFFFFFFFFu;
    uint32_t id_ColIdExpression = 0xFFFFFFFFu;
    uint32_t id_ExpressionAsCollabel = 0xFFFFFFFFu;
    uint32_t id_Expression = 0xFFFFFFFFu;
    uint32_t id_ColumnReference = 0xFFFFFFFFu;
    std::unordered_set<uint32_t> colref_whitelist_ids;

    Checker(const GrammarSpec& spec_p, const std::vector<Token>& tokens_p,
            DialectProfile profile_p = DialectProfile::DUCKDB)
        : spec(spec_p), profile(profile_p), tokens(tokens_p) {
        id_ColumnDefinition = cached_rule_id(spec, "ColumnDefinition");
        id_Type = cached_rule_id(spec, "Type");
        id_GeneratedColumn = cached_rule_id(spec, "GeneratedColumn");
        id_InsertStatement = cached_rule_id(spec, "InsertStatement");
        id_OrAction = cached_rule_id(spec, "OrAction");
        id_OnConflictClause = cached_rule_id(spec, "OnConflictClause");
        id_InsertColumnList = cached_rule_id(spec, "InsertColumnList");
        id_OverridingClause = cached_rule_id(spec, "OverridingClause");
        id_InsertValues = cached_rule_id(spec, "InsertValues");
        id_DefaultValues = cached_rule_id(spec, "DefaultValues");
        id_CascadeKeyAction = cached_rule_id(spec, "CascadeKeyAction");
        id_SetNullKeyAction = cached_rule_id(spec, "SetNullKeyAction");
        id_SetDefaultKeyAction = cached_rule_id(spec, "SetDefaultKeyAction");
        id_WithClause = cached_rule_id(spec, "WithClause");
        id_WithStatement = cached_rule_id(spec, "WithStatement");
        id_ColIdOrString = cached_rule_id(spec, "ColIdOrString");
        id_QuestionMarkNumberedParameter =
            cached_rule_id(spec, "QuestionMarkNumberedParameter");
        id_NumberedParameter = cached_rule_id(spec, "NumberedParameter");
        id_FunctionExpressionArgumentList =
            cached_rule_id(spec, "FunctionExpressionArgumentList");
        id_FunctionArgumentList = cached_rule_id(spec, "FunctionArgumentList");
        id_DistinctOrAll = cached_rule_id(spec, "DistinctOrAll");
        id_DistinctKeyword = cached_rule_id(spec, "DistinctKeyword");
        id_AllKeyword = cached_rule_id(spec, "AllKeyword");
        id_UpdateSetColumnTarget = cached_rule_id(spec, "UpdateSetColumnTarget");
        id_DotIdentifier = cached_rule_id(spec, "DotIdentifier");
        id_SimpleSelect = cached_rule_id(spec, "SimpleSelect");
        id_WindowClause = cached_rule_id(spec, "WindowClause");
        id_WindowDefinition = cached_rule_id(spec, "WindowDefinition");
        id_WindowFrameDefinition = cached_rule_id(spec, "WindowFrameDefinition");
        id_OverClause = cached_rule_id(spec, "OverClause");
        id_IdentifierWindowFrame = cached_rule_id(spec, "IdentifierWindowFrame");
        id_ParensIdentifier = cached_rule_id(spec, "ParensIdentifier");
        id_BaseWindowName = cached_rule_id(spec, "BaseWindowName");
        id_WindowFrameContents = cached_rule_id(spec, "WindowFrameContents");
        id_WindowPartition = cached_rule_id(spec, "WindowPartition");
        id_OrderByClause = cached_rule_id(spec, "OrderByClause");
        id_FrameClause = cached_rule_id(spec, "FrameClause");
        id_Framing = cached_rule_id(spec, "Framing");
        id_FrameExtent = cached_rule_id(spec, "FrameExtent");
        id_BetweenFrameExtent = cached_rule_id(spec, "BetweenFrameExtent");
        id_SingleFrameExtent = cached_rule_id(spec, "SingleFrameExtent");
        id_FrameBound = cached_rule_id(spec, "FrameBound");
        id_FrameUnbounded = cached_rule_id(spec, "FrameUnbounded");
        id_FrameCurrentRow = cached_rule_id(spec, "FrameCurrentRow");
        id_FrameExpression = cached_rule_id(spec, "FrameExpression");
        id_WindowFrameNameContents = cached_rule_id(spec, "WindowFrameNameContents");
        id_WindowFrameNameContentsParens =
            cached_rule_id(spec, "WindowFrameNameContentsParens");
        id_WindowFrameContentsParens =
            cached_rule_id(spec, "WindowFrameContentsParens");
        id_Identifier = cached_rule_id(spec, "Identifier");
        id_SelectClause = cached_rule_id(spec, "SelectClause");
        id_TargetList = cached_rule_id(spec, "TargetList");
        id_DistinctClause = cached_rule_id(spec, "DistinctClause");
        id_ExpressionStatement = cached_rule_id(spec, "ExpressionStatement");
        id_ExpressionAlias = cached_rule_id(spec, "ExpressionAlias");
        id_ColIdExpression = cached_rule_id(spec, "ColIdExpression");
        id_ExpressionAsCollabel = cached_rule_id(spec, "ExpressionAsCollabel");
        id_Expression = cached_rule_id(spec, "Expression");
        id_ColumnReference = cached_rule_id(spec, "ColumnReference");
        for (const char* name : {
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
             }) {
            uint32_t id = cached_rule_id(spec, name);
            if (id != 0xFFFFFFFFu) colref_whitelist_ids.insert(id);
        }
    }

    bool reject(const std::string& message) {
        error = message;
        return false;
    }

    bool has_id(uint32_t id) const { return id != 0xFFFFFFFFu; }

    // ------------------------------------------------------------------
    // Generic global checks (plus window-in-window ancestor check)
    // ------------------------------------------------------------------
    bool walk_global(const Node* node, bool inside_window_definition) {
        if (!node) return true;
        auto& seen = inside_window_definition ? seen_inside_window : seen_outside_window;
        if (!seen.insert(node).second) return true;
        if (node->kind == NodeKind::RULE) {
            uint32_t id = node->rule_id;
            if (id == id_ColumnDefinition && has_id(id)) {
                if (profile != DialectProfile::SQLITE &&
                    !check_column_definition(node)) {
                    return false;
                }
            } else if (id == id_InsertStatement && has_id(id)) {
                if (!check_insert_statement(node)) return false;
            } else if (has_id(id) &&
                       (id == id_CascadeKeyAction || id == id_SetNullKeyAction ||
                        id == id_SetDefaultKeyAction) &&
                       profile != DialectProfile::SQLITE) {
                return reject(
                    "FOREIGN KEY constraints cannot use CASCADE, SET NULL or SET DEFAULT");
            } else if (id == id_UpdateSetColumnTarget && has_id(id)) {
                if (!check_update_set_target(node)) return false;
            } else if (has_id(id) &&
                       (id == id_QuestionMarkNumberedParameter ||
                        id == id_NumberedParameter)) {
                if (!check_numbered_parameter(node)) return false;
            } else if (id == id_FunctionExpressionArgumentList && has_id(id)) {
                if (!check_function_argument_list(node)) return false;
            } else if (id == id_WithClause && has_id(id)) {
                if (!check_with_clause(node)) return false;
            } else if (id == id_SelectClause && has_id(id)) {
                if (!check_select_clause(node)) return false;
            } else if (id == id_ExpressionStatement && has_id(id)) {
                if (!check_expression_statement(node)) return false;
            } else if (id == id_OverClause && has_id(id) &&
                       inside_window_definition && profile != DialectProfile::SQLITE) {
                return reject(
                    "window functions are not allowed in window definitions");
            }
        }
        bool child_inside =
            inside_window_definition ||
            (node->kind == NodeKind::RULE && node->rule_id == id_WindowFrameDefinition &&
             has_id(id_WindowFrameDefinition));
        for (const Node* child : node->children) {
            if (!walk_global(child, child_inside)) return false;
        }
        return true;
    }

    bool check_column_definition(const Node* node) {
        auto elements = rule_body_elements(node);
        bool has_type = false;
        bool has_generated = false;
        for (const Node* element : elements) {
            const Node* inner = optional_inner(element);
            if (!inner) continue;
            if (inner->kind == NodeKind::RULE && inner->rule_id == id_Type &&
                has_id(id_Type)) {
                has_type = true;
            }
            if (inner->kind == NodeKind::RULE &&
                inner->rule_id == id_GeneratedColumn && has_id(id_GeneratedColumn)) {
                has_generated = true;
            }
        }
        if (!has_type && !has_generated) {
            std::string name;
            if (!elements.empty()) {
                name = first_text_of_node(elements[0], tokens);
            }
            return reject("Column " + name +
                          " must have a type or be defined as a GENERATED column.");
        }
        return true;
    }

    const Node* optional_direct_rule(const std::vector<const Node*>& elements,
                                     uint32_t rule_id) const {
        if (!has_id(rule_id)) return nullptr;
        for (const Node* element : elements) {
            const Node* inner = optional_inner(element);
            if (is_rule(inner, rule_id)) return inner;
        }
        return nullptr;
    }

    const Node* direct_rule(const std::vector<const Node*>& elements,
                            uint32_t rule_id) const {
        if (!has_id(rule_id)) return nullptr;
        for (const Node* element : elements) {
            if (is_rule(element, rule_id)) return element;
        }
        return nullptr;
    }

    bool check_insert_statement(const Node* node) {
        auto elements = rule_body_elements(node);
        const Node* or_action = optional_direct_rule(elements, id_OrAction);
        const Node* on_conflict =
            optional_direct_rule(elements, id_OnConflictClause);
        if (profile != DialectProfile::SQLITE && or_action && on_conflict) {
            return reject(
                "You can not provide both OR REPLACE|IGNORE and an ON CONFLICT clause, please remove the first if you want to have more granular control");
        }
        const Node* insert_values = direct_rule(elements, id_InsertValues);
        bool default_values = false;
        if (insert_values && has_id(id_DefaultValues)) {
            auto found = collect_rule_nodes(insert_values, id_DefaultValues);
            default_values = !found.empty();
        }
        if (default_values) {
            const Node* column_list =
                optional_direct_rule(elements, id_InsertColumnList);
            if (column_list) {
                return reject(
                    "You can not provide both a column list and DEFAULT VALUES, please remove one of the two");
            }
            const Node* overriding =
                optional_direct_rule(elements, id_OverridingClause);
            if (overriding) {
                return reject(
                    "OVERRIDING SYSTEM|USER VALUE can not be combined with DEFAULT VALUES, please remove one of the two");
            }
        }
        return true;
    }

    bool check_update_set_target(const Node* node) {
        if (!has_id(id_DotIdentifier)) return true;
        auto dots = collect_rule_nodes(node, id_DotIdentifier);
        if (!dots.empty()) {
            return reject("Qualified column names in UPDATE .. SET not supported");
        }
        return true;
    }

    bool check_numbered_parameter(const Node* node) {
        auto elements = rule_body_elements(node);
        if (elements.size() < 2) return true;
        const Node* number_node = unwrap_optional(elements[1]);
        if (!number_node) return true;
        std::string text;
        if (number_node->begin_tok < tokens.size()) {
            text = tokens[number_node->begin_tok].text;
        }
        int64_t value = 0;
        bool parsed = parse_parameter_number(text, value);
        bool valid = parsed && (profile_config(profile).sqlite_semantic_policy
                                    ? value >= 0
                                    : value > 0);
        if (!valid) {
            return reject("Parameter numbers must be greater than 0");
        }
        return true;
    }

    bool check_function_argument_list(const Node* node) {
        if (profile_config(profile).sqlite_semantic_policy) return true;
        auto elements = rule_body_elements(node);
        if (elements.size() < 2) return true;
        const Node* distinct_all = optional_inner(elements[0]);
        const Node* arg_list = optional_inner(elements[1]);
        if (distinct_all && !arg_list) {
            bool is_distinct = false;
            if (has_id(id_DistinctKeyword)) {
                is_distinct =
                    !collect_rule_nodes(distinct_all, id_DistinctKeyword).empty();
            }
            return reject(is_distinct ? "DISTINCT requires at least one argument"
                                      : "ALL requires at least one argument");
        }
        return true;
    }

    void collect_with_statements(const Node* node, std::vector<const Node*>& out,
                                 bool is_root) {
        if (!node) return;
        if (!is_root && node->kind == NodeKind::RULE &&
            node->rule_id == id_WithClause && has_id(id_WithClause)) {
            return;
        }
        if (node->kind == NodeKind::RULE && node->rule_id == id_WithStatement &&
            has_id(id_WithStatement)) {
            out.push_back(node);
            // Still descend? A WithStatement's own body may contain a nested
            // WithClause (stopped above); no sibling WithStatements inside.
            return;
        }
        for (const Node* child : node->children) {
            collect_with_statements(child, out, false);
        }
    }

    std::string with_statement_name(const Node* ws) const {
        auto elements = rule_body_elements(ws);
        const Node* name_node = nullptr;
        for (const Node* element : elements) {
            const Node* candidate = unwrap_optional(element);
            if (candidate && candidate->kind == NodeKind::RULE &&
                candidate->rule_id == id_ColIdOrString && has_id(id_ColIdOrString)) {
                name_node = candidate;
                break;
            }
        }
        if (!name_node && !elements.empty()) name_node = unwrap_optional(elements[0]);
        if (!name_node) return std::string();
        return normalize_identifier_text(first_text_of_node(name_node, tokens));
    }

    bool check_with_clause(const Node* node) {
        if (profile_config(profile).sqlite_semantic_policy) return true;
        std::vector<const Node*> statements;
        collect_with_statements(node, statements, true);
        std::set<std::string> seen;
        for (const Node* ws : statements) {
            std::string name = with_statement_name(ws);
            if (name.empty()) continue;
            if (seen.count(name)) {
                return reject("Duplicate CTE name \"" + name + "\"");
            }
            seen.insert(name);
        }
        return true;
    }

    // ------------------------------------------------------------------
    // Window scoping checks: duplicate definitions, nonexistent named
    // windows, and named references (OVER w / OVER (w) / base window name).
    // ------------------------------------------------------------------
    bool check_select_clause(const Node* node) {
        if (!has_id(id_TargetList)) return true;
        auto elements = rule_body_elements(node);
        for (const Node* element : elements) {
            const Node* inner = optional_inner(element);
            if (is_rule(inner, id_TargetList)) return true;
        }
        return reject("SELECT clause without a selection list");
    }

    // True if the expression subtree is only a column reference possibly
    // wrapped in parentheses (DuckDB ExpressionClass::COLUMN_REF).
    bool collect_pure_colrefs(const Node* node, std::vector<const Node*>& out) const {
        if (!node) return true;
        if (node->kind == NodeKind::RULE) {
            uint32_t id = node->rule_id;
            if (has_id(id_ColumnReference) && id == id_ColumnReference) {
                out.push_back(node);
                return true;
            }
            if (colref_whitelist_ids.find(id) == colref_whitelist_ids.end()) {
                return false;
            }
        }
        for (const Node* child : node->children) {
            if (!collect_pure_colrefs(child, out)) return false;
        }
        return true;
    }

    const Node* expression_alias_inner(const Node* alias) const {
        const Node* selected = choice_selected_child(alias);
        if (!selected || selected->kind != NodeKind::RULE) return nullptr;
        if (has_id(id_Expression) && selected->rule_id == id_Expression) {
            return selected;
        }
        bool is_wrapper =
            (has_id(id_ExpressionAsCollabel) &&
             selected->rule_id == id_ExpressionAsCollabel) ||
            (has_id(id_ColIdExpression) && selected->rule_id == id_ColIdExpression);
        if (!is_wrapper) return nullptr;
        auto elements = rule_body_elements(selected);
        for (const Node* element : elements) {
            const Node* inner = unwrap_optional(element);
            if (is_rule(inner, id_Expression)) return inner;
        }
        return nullptr;
    }

    size_t count_column_reference_names(const Node* colref) const {
        if (!colref) return 0;
        size_t names = 0;
        size_t end = colref->end_tok;
        if (end > tokens.size()) end = tokens.size();
        for (size_t i = colref->begin_tok; i < end; ++i) {
            if (tokens[i].text == ".") continue;
            ++names;
        }
        return names;
    }

    bool check_expression_statement(const Node* node) {
        if (!has_id(id_ExpressionAlias) || !has_id(id_Expression)) return true;
        auto aliases = collect_rule_nodes(node, id_ExpressionAlias);
        if (aliases.empty()) return true;
        std::stable_sort(aliases.begin(), aliases.end(),
                         [](const Node* a, const Node* b) {
                             return a->begin_tok < b->begin_tok;
                         });
        bool any_column_ref = false;
        size_t first_colref_names = 0;
        for (const Node* alias : aliases) {
            const Node* inner = expression_alias_inner(alias);
            if (!inner) continue;
            std::vector<const Node*> refs;
            if (!collect_pure_colrefs(inner, refs)) continue;
            if (refs.size() != 1) continue;
            if (!any_column_ref) {
                any_column_ref = true;
                first_colref_names = count_column_reference_names(refs[0]);
            }
        }
        if (any_column_ref && aliases.size() > 1) {
            return reject(
                "Mix of table names and expressions is not supported. Use SELECT to explicitly specify what you want to query.");
        }
        if (any_column_ref && first_colref_names >= 4) {
            return reject(
                "Too many qualifiers encountered. Expected \"catalog.schema.table\" or \"schema.table\"");
        }
        return true;
    }

    struct WindowInfo {
        bool has_order_by = false;
        bool has_partition_by = false;
        bool frame_nondefault = false;
    };

    struct WindowScope {
        std::unordered_map<std::string, WindowInfo> windows;
        int id = 0;
    };

    std::unordered_set<const Node*> seen_inside_window;
    std::unordered_set<const Node*> seen_outside_window;
    std::set<std::pair<const Node*, int>> seen_scoped;
    int next_scope_id = 1;

    enum class FrameBoundary {
        UnboundedPreceding,
        UnboundedFollowing,
        CurrentRowRange,
        ExprPrecedingRange,
        ExprFollowingRange,
        Invalid,
    };

    struct ParsedBound {
        FrameBoundary boundary = FrameBoundary::Invalid;
        bool has_expr = false;
    };

    void collect_window_definitions(const Node* node,
                                    std::vector<const Node*>& out) {
        if (!node) return;
        if (node->kind == NodeKind::RULE) {
            if (node->rule_id == id_SimpleSelect && has_id(id_SimpleSelect)) {
                return;
            }
            if (node->rule_id == id_WindowDefinition &&
                has_id(id_WindowDefinition)) {
                out.push_back(node);
                return;
            }
        }
        for (const Node* child : node->children) {
            collect_window_definitions(child, out);
        }
    }

    std::string window_definition_name(const Node* wd) const {
        auto elements = rule_body_elements(wd);
        for (const Node* element : elements) {
            const Node* candidate = unwrap_optional(element);
            if (is_rule(candidate, id_Identifier)) {
                return identifier_from_node(candidate, tokens, id_Identifier);
            }
        }
        return identifier_from_node(wd, tokens, id_Identifier);
    }

    std::string window_reference_name(const Node* node) const {
        return identifier_from_node(node, tokens, id_Identifier);
    }

    static FrameBoundary convert_boundary(FrameBoundary boundary,
                                          const std::string& framing) {
        if (framing == "rows") {
            if (boundary == FrameBoundary::CurrentRowRange) {
                return FrameBoundary::CurrentRowRange;  // distinct enum value in upstream; only equality with default matters
            }
        }
        (void)boundary;
        return boundary;
    }

    const Node* choice_selected_child(const Node* node) const {
        if (!node) return nullptr;
        const Node* body = rule_body(node);
        if (!body) return nullptr;
        if (body->kind == NodeKind::CHOICE && !body->children.empty()) {
            return body->children.front();
        }
        return body;
    }

    ParsedBound parse_frame_bound(const Node* bound_node) const {
        ParsedBound result;
        if (!bound_node) return result;
        const Node* selected = choice_selected_child(bound_node);
        while (selected && selected->kind == NodeKind::RULE &&
               selected->rule_id == id_FrameBound && selected != bound_node) {
            selected = choice_selected_child(selected);
        }
        std::string first = lower_ascii(first_text_of_node(bound_node, tokens));
        if (first == "unbounded" || first == "current") {
            if (first == "unbounded") {
                std::string direction;
                if (bound_node->begin_tok + 1 < tokens.size() &&
                    bound_node->begin_tok + 1 < bound_node->end_tok) {
                    direction = lower_ascii(tokens[bound_node->begin_tok + 1].text);
                }
                result.boundary = direction == "preceding"
                                      ? FrameBoundary::UnboundedPreceding
                                      : FrameBoundary::UnboundedFollowing;
                return result;
            }
            result.boundary = FrameBoundary::CurrentRowRange;
            return result;
        }
        result.has_expr = true;
        std::string last;
        if (bound_node->end_tok > bound_node->begin_tok &&
            bound_node->end_tok - 1 < tokens.size()) {
            last = lower_ascii(tokens[bound_node->end_tok - 1].text);
        }
        result.boundary = last == "preceding" ? FrameBoundary::ExprPrecedingRange
                                              : FrameBoundary::ExprFollowingRange;
        (void)selected;
        return result;
    }

    // Returns false with error set when TransformFrameClause would throw.
    bool analyze_frame_clause(const Node* frame_clause, bool& frame_default) {
        frame_default = false;
        auto elements = rule_body_elements(frame_clause);
        if (elements.size() < 2) return true;
        const Node* framing_node = unwrap_optional(elements[0]);
        const Node* extent_node = unwrap_optional(elements[1]);
        if (!framing_node || !extent_node) return true;
        std::string framing = lower_ascii(first_text_of_node(framing_node, tokens));
        const Node* selected_extent = choice_selected_child(extent_node);
        bool single = false;
        ParsedBound start;
        ParsedBound end;
        if (is_rule(selected_extent, id_BetweenFrameExtent)) {
            auto extent_els = rule_body_elements(selected_extent);
            std::vector<const Node*> bounds;
            for (const Node* el : extent_els) {
                const Node* inner = unwrap_optional(el);
                if (inner && inner->kind == NodeKind::RULE &&
                    inner->rule_id == id_FrameBound) {
                    bounds.push_back(inner);
                } else if (inner) {
                    auto found = has_id(id_FrameBound)
                                     ? collect_rule_nodes(inner, id_FrameBound)
                                     : std::vector<const Node*>();
                    if (!found.empty()) bounds.push_back(found.front());
                }
            }
            if (bounds.size() >= 2) {
                start = parse_frame_bound(bounds[0]);
                end = parse_frame_bound(bounds[1]);
            }
        } else if (is_rule(selected_extent, id_SingleFrameExtent)) {
            single = true;
            const Node* bound = nullptr;
            if (has_id(id_FrameBound)) {
                auto found = collect_rule_nodes(selected_extent, id_FrameBound);
                if (!found.empty()) bound = found.front();
            }
            start = parse_frame_bound(bound ? bound : selected_extent);
            end.boundary = FrameBoundary::Invalid;
        } else {
            return true;
        }
        if (single) {
            if (start.boundary == FrameBoundary::ExprFollowingRange) {
                return reject(
                    "Frame starting from following row cannot end with current row");
            }
        } else {
            if (start.boundary == FrameBoundary::CurrentRowRange &&
                end.boundary == FrameBoundary::ExprPrecedingRange) {
                return reject(
                    "Frame starting from current row cannot have preceding rows");
            }
            if (start.boundary == FrameBoundary::ExprFollowingRange &&
                (end.boundary == FrameBoundary::CurrentRowRange ||
                 end.boundary == FrameBoundary::ExprPrecedingRange)) {
                return reject(
                    "Frame starting from following row cannot have preceding rows");
            }
        }
        if (start.boundary == FrameBoundary::UnboundedFollowing) {
            return reject("Frame start cannot be UNBOUNDED FOLLOWING");
        }
        if (!single && end.boundary == FrameBoundary::UnboundedPreceding) {
            return reject("Frame end cannot be UNBOUNDED PRECEDING");
        }
        if (framing == "rows" || framing == "groups") {
            return true;
        }
        if (framing != "range") return true;
        frame_default = !start.has_expr && !end.has_expr && !single &&
                        start.boundary == FrameBoundary::UnboundedPreceding &&
                        end.boundary == FrameBoundary::CurrentRowRange;
        return true;
    }

    bool analyze_window_frame_definition(const Node* wf, WindowScope* scope,
                                         WindowInfo& out) {
        out = WindowInfo{};
        const Node* contents = nullptr;
        if (has_id(id_WindowFrameContents)) {
            auto found = collect_rule_nodes(wf, id_WindowFrameContents);
            if (!found.empty()) contents = found.front();
        }
        const Node* base_name_node = nullptr;
        if (has_id(id_BaseWindowName)) {
            auto bases = collect_rule_nodes(wf, id_BaseWindowName);
            size_t limit = contents ? contents->begin_tok : static_cast<size_t>(-1);
            for (const Node* base : bases) {
                if (base->begin_tok < limit) {
                    base_name_node = base;
                    break;
                }
            }
        }
        bool has_partition = false;
        bool has_order = false;
        bool frame_default = true;
        if (contents) {
            auto elements = rule_body_elements(contents);
            for (const Node* element : elements) {
                const Node* inner = optional_inner(element);
                if (is_rule(inner, id_WindowPartition) && has_id(id_WindowPartition)) {
                    has_partition = true;
                } else if (is_rule(inner, id_OrderByClause) &&
                           has_id(id_OrderByClause)) {
                    has_order = true;
                } else if (is_rule(inner, id_FrameClause) && has_id(id_FrameClause)) {
                    if (!analyze_frame_clause(inner, frame_default)) return false;
                }
            }
        }
        bool frame_nondefault = !frame_default;
        if (base_name_node) {
            std::string name = window_reference_name(base_name_node);
            if (name == "partition" || name == "range" || name == "rows" ||
                name == "groups") {
                return reject("Invalid window name \"" + name + "\"");
            }
            WindowInfo base;
            if (!scope || scope->windows.find(name) == scope->windows.end()) {
                return reject("window \"" + name + "\" does not exist");
            }
            base = scope->windows[name];
            if (base.frame_nondefault) {
                return reject("cannot copy window \"" + name +
                              "\" because it has a frame clause");
            }
            if (base.has_order_by && has_order) {
                return reject("Cannot override ORDER BY clause of window \"" +
                              name + "\"");
            }
            if (base.has_partition_by && has_partition) {
                return reject("Cannot override PARTITION BY clause of window \"" +
                              name + "\"");
            }
            out.has_order_by = base.has_order_by || has_order;
            out.has_partition_by = base.has_partition_by || has_partition;
            out.frame_nondefault = frame_nondefault;
        } else {
            out.has_order_by = has_order;
            out.has_partition_by = has_partition;
            out.frame_nondefault = frame_nondefault;
        }
        return true;
    }

    const Node* find_direct_rule_child(const Node* rule, uint32_t rule_id) const {
        if (!rule || !has_id(rule_id)) return nullptr;
        auto elements = rule_body_elements(rule);
        for (const Node* element : elements) {
            const Node* candidate = unwrap_optional(element);
            if (is_rule(candidate, rule_id)) return candidate;
        }
        return nullptr;
    }

    bool check_simple_select(const Node* node) {
        WindowScope scope;
        scope.id = next_scope_id++;
        auto elements = rule_body_elements(node);
        const Node* window_clause = nullptr;
        size_t window_clause_index = 0;
        for (size_t i = 0; i < elements.size(); ++i) {
            const Node* inner = optional_inner(elements[i]);
            if (is_rule(inner, id_WindowClause)) {
                window_clause = inner;
                window_clause_index = i;
                break;
            }
        }
        if (window_clause) {
            std::vector<const Node*> defs;
            collect_window_definitions(window_clause, defs);
            std::stable_sort(defs.begin(), defs.end(),
                             [](const Node* a, const Node* b) {
                                 return a->begin_tok < b->begin_tok;
                             });
            for (const Node* def : defs) {
                const Node* wf = find_direct_rule_child(def, id_WindowFrameDefinition);
                WindowInfo info;
                if (wf) {
                    if (!analyze_window_frame_definition(wf, &scope, info)) {
                        return false;
                    }
                }
                // References / nested queries inside the definition still see
                // only previously registered windows.
                if (!walk_scoped(def, &scope)) return false;
                std::string name = window_definition_name(def);
                if (scope.windows.count(name)) {
                    return reject("window \"" + name + "\" is already defined");
                }
                scope.windows.emplace(name, info);
            }
        }
        for (size_t i = 0; i < elements.size(); ++i) {
            if (window_clause && i == window_clause_index) continue;
            if (!walk_scoped(elements[i], &scope)) return false;
        }
        return true;
    }

    bool walk_scoped(const Node* node, WindowScope* scope) {
        if (!node) return true;
        int scope_id = scope ? scope->id : 0;
        if (!seen_scoped.emplace(node, scope_id).second) return true;
        if (node->kind == NodeKind::RULE) {
            uint32_t id = node->rule_id;
            if (id == id_SimpleSelect && has_id(id_SimpleSelect)) {
                return check_simple_select(node);
            }
            if (id == id_WindowFrameDefinition && has_id(id_WindowFrameDefinition)) {
                WindowInfo unused;
                if (!analyze_window_frame_definition(node, scope, unused)) {
                    return false;
                }
            }
            bool is_ref = false;
            bool is_base = false;
            bool is_parens_ref = false;
            if (has_id(id_IdentifierWindowFrame) && id == id_IdentifierWindowFrame) {
                is_ref = true;
            } else if (has_id(id_ParensIdentifier) && id == id_ParensIdentifier) {
                is_ref = true;
                is_parens_ref = true;
            } else if (has_id(id_BaseWindowName) && id == id_BaseWindowName) {
                is_ref = true;
                is_base = true;
            }
            if (is_ref) {
                std::string name = window_reference_name(node);
                if (is_base && (name == "partition" || name == "range" ||
                                name == "rows" || name == "groups")) {
                    return reject("Invalid window name \"" + name + "\"");
                }
                if (!scope || scope->windows.find(name) == scope->windows.end()) {
                    return reject("window \"" + name + "\" does not exist");
                }
                if (is_parens_ref && scope->windows[name].frame_nondefault) {
                    return reject("cannot copy window \"" + name +
                                  "\" because it has a frame clause");
                }
                return true;
            }
        }
        for (const Node* child : node->children) {
            if (!walk_scoped(child, scope)) return false;
        }
        return true;
    }

    bool run(const Node* root) {
        // Validate that root actually contains the required top-level matcher
        // root node before checking.
        if (!walk_global(root, false)) return false;
        if (!profile_config(profile).sqlite_semantic_policy &&
            !walk_scoped(root, nullptr)) {
            return false;
        }
        return true;
    }
};

}  // namespace

bool validate_semantics(const GrammarSpec& spec, const std::vector<Token>& tokens,
                        const Node* root, std::string& error_message) {
    return validate_semantics_with_profile(spec, tokens, root, error_message,
                                           DialectProfile::DUCKDB);
}

bool validate_semantics_with_profile(const GrammarSpec& spec,
                                     const std::vector<Token>& tokens, const Node* root,
                                     std::string& error_message, DialectProfile profile) {
    Checker checker(spec, tokens, profile);
    if (!checker.run(root)) {
        error_message = checker.error;
        return false;
    }
    return true;
}

}  // namespace dendro_peg

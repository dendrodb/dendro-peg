// Atomic matchers ported from DuckDB v2.0.1:
//   matcher/identifier_matcher.hpp, number_literal_matcher.hpp,
//   string_literal_matcher.hpp, operator_matcher.hpp, dotted_name_matcher.hpp,
//   end_of_input_matcher.hpp, special_string_utils.hpp
// DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

#include "dendro_peg/runtime.hpp"

#include <algorithm>
#include <string>

namespace dendro_peg {

namespace {

inline bool is_digit(char c) { return c >= '0' && c <= '9'; }

inline bool is_alpha(char c) {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z');
}

inline bool string_util_is_operator(char c) {
    if (c == '_') return false;
    if (c >= '!' && c <= '/') return true;
    if (c >= ':' && c <= '@') return true;
    if (c >= '[' && c <= '`') return true;
    if (c >= '{' && c <= '~') return true;
    return false;
}

inline bool is_single_byte_operator(char c) {
    switch (c) {
    case '(':
    case ')':
    case '{':
    case '}':
    case '[':
    case ']':
    case ',':
    case ':':
    case '?':
    case '$':
    case '#':
        return true;
    default:
        return false;
    }
}

inline bool is_space(char c) {
    return c == ' ' || c == '\t' || c == '\n' || c == '\v' || c == '\f' || c == '\r';
}

bool character_is_initial_number(char c) { return is_digit(c) || c == '.'; }

bool character_is_scientific(char c) { return c == 'e' || c == 'E'; }

bool character_is_number(char c) {
    if (character_is_initial_number(c)) return true;
    switch (c) {
    case 'e':
    case 'E':
    case '_':
        return true;
    default:
        return false;
    }
}

bool character_is_control_flow(char c) {
    return c == '\'' || c == ';' || c == '"' || c == '.';
}

// Tokenizer::CharacterIsKeyword
bool character_is_keyword(char c) {
    if (is_single_byte_operator(c)) return false;
    if (string_util_is_operator(c)) return false;
    if (is_space(c)) return false;
    if (character_is_control_flow(c)) return false;
    return true;
}

// Tokenizer::CharacterIsOperator (narrow operator alphabet)
bool character_is_operator(char c) {
    switch (c) {
    case '+':
    case '-':
    case '*':
    case '/':
    case '%':
    case '^':
    case '<':
    case '>':
    case '=':
    case '~':
    case '!':
    case '@':
    case '&':
    case '|':
        return true;
    default:
        return false;
    }
}

uint8_t identifier_mask(SuggestionState state) {
    switch (state) {
    case SuggestionState::BareLabel:
        return KEYWORD_BARE_LABEL;
    case SuggestionState::TypeName:
        return KEYWORD_UNRESERVED | KEYWORD_TYPE_NAME;
    case SuggestionState::ScalarFunctionName:
    case SuggestionState::TableFunctionName:
        return KEYWORD_UNRESERVED | KEYWORD_TYPE_FUNC;
    default:
        return KEYWORD_UNRESERVED | KEYWORD_COL_NAME;
    }
}

bool supports_string_literal(SuggestionState state) {
    return state == SuggestionState::TableName || state == SuggestionState::FileName;
}

bool is_quote_delimiter(char c) { return c == '"' || c == '`'; }

bool is_quoted(const std::string& text) {
    if (text.size() < 2) return false;
    return is_quote_delimiter(text.front()) && text.front() == text.back();
}

bool is_bracket_quoted(const std::string& text) {
    return text.size() >= 2 && text.front() == '[' && text.back() == ']';
}

bool is_single_quoted(const std::string& text) {
    return !text.empty() && text.front() == '\'' && text.back() == '\'';
}

bool is_identifier(const std::string& text, SuggestionState state,
                   DialectProfile profile) {
    if (text.empty()) return false;
    if (is_single_quoted(text) && supports_string_literal(state)) return true;
    if (is_quoted(text)) return true;
    if (profile_config(profile).bracket_identifiers && is_bracket_quoted(text)) {
        return true;
    }
    if (character_is_initial_number(text[0])) return false;
    if (text.back() == '\'') return false;
    return character_is_keyword(text[0]);
}

bool has_special_precedence(const std::string& op) {
    switch (op.size()) {
    case 1:
        switch (op[0]) {
        case '=':
        case '<':
        case '>':
        case '~':
            return true;
        default:
            return false;
        }
    case 2:
        return op == "->" || op == "<=" || op == ">=" || op == "!=" || op == "==" ||
               op == "<>" || op == "~~" || op == "~*" || op == "!~";
    case 3:
        return op == "~~*" || op == "~~~" || op == "!~~" || op == "!~*";
    case 4:
        return op == "!~~*";
    default:
        return false;
    }
}

enum class SpecialStringCharacter {
    STANDARD = 0,
    NATIONAL_STRING,
    HEXADECIMAL_STRING,
    ESCAPE_STRING,
    BIT_STRING
};

struct SpecialStringInfo {
    SpecialStringCharacter type;
    size_t prefix_len;
};

SpecialStringInfo get_special_string_info(const std::string& text) {
    if (text.empty()) return {SpecialStringCharacter::STANDARD, 0};
    char c = text[0];
    if (c == '\'') return {SpecialStringCharacter::STANDARD, 1};
    if (text.size() > 1 && text[1] == '\'') {
        switch (c) {
        case 'N':
        case 'n':
            return {SpecialStringCharacter::NATIONAL_STRING, 2};
        case 'X':
        case 'x':
            return {SpecialStringCharacter::HEXADECIMAL_STRING, 2};
        case 'B':
        case 'b':
            return {SpecialStringCharacter::BIT_STRING, 2};
        case 'E':
        case 'e':
            return {SpecialStringCharacter::ESCAPE_STRING, 2};
        default:
            return {SpecialStringCharacter::STANDARD, 1};
        }
    }
    return {SpecialStringCharacter::STANDARD, 1};
}

bool is_single_quoted_string_literal(const std::string& text,
                                     const SpecialStringInfo& info) {
    if (info.prefix_len == 0) return false;
    size_t minimum_literal_length = info.prefix_len + 1;
    if (text.size() < minimum_literal_length) return false;
    size_t opening_quote_position = info.prefix_len - 1;
    if (text[opening_quote_position] != '\'') return false;
    return text.back() == '\'';
}

bool try_get_dollar_quote_delimiter_length(const Token& token, size_t& delimiter_length) {
    if (token.unterminated || token.text.empty() || token.text.front() != '$') {
        return false;
    }
    size_t delimiter_end = token.text.find('$', 1);
    if (delimiter_end == std::string::npos) return false;
    delimiter_length = delimiter_end + 1;
    size_t minimum_literal_length = delimiter_length * 2;
    if (token.text.size() < minimum_literal_length) return false;
    std::string delimiter = token.text.substr(0, delimiter_length);
    return token.text.size() >= delimiter.size() &&
           token.text.compare(token.text.size() - delimiter.size(), delimiter.size(),
                              delimiter) == 0;
}

bool is_string_literal(const Token& token, const SpecialStringInfo& string_info) {
    size_t delimiter_length;
    return is_single_quoted_string_literal(token.text, string_info) ||
           try_get_dollar_quote_delimiter_length(token, delimiter_length);
}

bool is_name_part(const Token& token) {
    if (token.text.empty()) return false;
    switch (token.type) {
    case TokenType::KEYWORD:
    case TokenType::IDENTIFIER:
    case TokenType::NUMBER_LITERAL:
        return true;
    case TokenType::OPERATOR:
        return token.text == "." || token.text == "-";
    default:
        return false;
    }
}

bool is_dotted_name(const std::string& text) {
    size_t label_count = 0;
    size_t word_length = 0;
    for (size_t i = 0; i <= text.size(); ++i) {
        char c = i < text.size() ? text[i] : '.';
        if (c == '.' || c == '-') {
            if (word_length == 0) return false;
            word_length = 0;
            if (c == '.') {
                ++label_count;
            }
            continue;
        }
        if (!is_alpha(c) && !is_digit(c) && c != '_' &&
            static_cast<unsigned char>(c) < 0x80) {
            return false;
        }
        ++word_length;
    }
    return label_count >= 2;
}

}  // namespace

Node* MatchState::make_node(NodeKind kind, uint32_t aux, size_t begin_tok,
                            size_t end_tok, std::vector<Node*> children) {
    pool.push_back(Node{kind, 0, aux, begin_tok, end_tok, std::move(children)});
    return &pool.back();
}

Node* MatchState::make_sequence(std::initializer_list<Node*> children) {
    std::vector<Node*> vec;
    vec.reserve(children.size());
    bool any = false;
    size_t begin_tok = 0;
    size_t end_tok = 0;
    for (auto* child : children) {
        vec.push_back(child);
        if (child && !any) {
            begin_tok = child->begin_tok;
            end_tok = child->end_tok;
            any = true;
        } else if (child) {
            end_tok = child->end_tok;
        }
    }
    return make_node(NodeKind::SEQUENCE, 0, begin_tok, end_tok, std::move(vec));
}

Node* MatchState::make_choice(size_t alt_index, Node* child) {
    std::vector<Node*> children;
    if (child) children.push_back(child);
    return make_node(NodeKind::CHOICE, static_cast<uint32_t>(alt_index),
                     child ? child->begin_tok : 0, child ? child->end_tok : 0,
                     std::move(children));
}

Node* MatchState::make_optional(Node* child) {
    std::vector<Node*> children;
    if (child) children.push_back(child);
    return make_node(NodeKind::OPTIONAL, 0, child ? child->begin_tok : 0,
                     child ? child->end_tok : 0, std::move(children));
}

Node* MatchState::make_repeat(const std::vector<Node*>& children) {
    size_t begin_tok = children.empty() ? 0 : children.front()->begin_tok;
    size_t end_tok = children.empty() ? 0 : children.back()->end_tok;
    return make_node(NodeKind::REPEAT, 0, begin_tok, end_tok, children);
}

Node* MatchState::make_optional_repeat(const std::vector<Node*>& children) {
    size_t begin_tok = children.empty() ? 0 : children.front()->begin_tok;
    size_t end_tok = children.empty() ? 0 : children.back()->end_tok;
    return make_node(NodeKind::OPTIONAL_REPEAT, 0, begin_tok, end_tok, children);
}

Node* MatchState::make_rule(uint32_t rule_id, Node* body, size_t begin_tok,
                            size_t end_tok) {
    std::vector<Node*> children;
    if (body) children.push_back(body);
    Node* node = make_node(NodeKind::RULE, 0, begin_tok, end_tok, std::move(children));
    node->rule_id = rule_id;
    return node;
}

Node* MatchState::match_literal(uint16_t literal_id) {
    const Token* token = current();
    if (!token || token->literal.id != literal_id || literal_id == 0) {
        return nullptr;
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::LITERAL, literal_id, idx, pos);
}

Node* MatchState::match_literal_set(const uint16_t* ids, size_t count) {
    const Token* token = current();
    if (!token || token->literal.id == 0 || count == 0) {
        return nullptr;
    }
    uint16_t id = token->literal.id;
    if (!std::binary_search(ids, ids + count, id)) {
        return nullptr;
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::LITERAL, id, idx, pos);
}

Node* MatchState::match_identifier(SuggestionState state) {
    const Token* token = current();
    if (!token) return nullptr;
    const auto& token_text = token->text;
    bool allowed_keyword = !token->literal.is_keyword() ||
                           token->literal.has_any_flags(identifier_mask(state));
    if (!allowed_keyword || !is_identifier(token_text, state, profile)) {
        return nullptr;
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::ATOM, static_cast<uint32_t>(AtomKind::IDENTIFIER),
                     idx, pos);
}

Node* MatchState::match_reserved_identifier(SuggestionState state) {
    const Token* token = current();
    if (!token) return nullptr;
    const auto& token_text = token->text;
    // ReservedIdentifierMatcher intentionally skips the keyword category filter;
    // IsIdentifier still rejects number-like and non-keyword starting tokens.
    if (!is_identifier(token_text, state, profile)) {
        return nullptr;
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::ATOM,
                     static_cast<uint32_t>(AtomKind::RESERVED_IDENTIFIER), idx, pos);
}

Node* MatchState::match_number_literal() {
    const Token* token = current();
    if (!token) return nullptr;
    const auto& token_text = token->text;
    if (token_text.empty() || !character_is_initial_number(token_text[0])) {
        return nullptr;
    }
    if (token_text.size() == 1 && token_text[0] == '.') {
        return nullptr;
    }
    bool scientific_notation = false;
    bool has_dot = token_text[0] == '.';
    for (size_t i = 1; i < token_text.size(); ++i) {
        if (token_text[i] == '.') {
            if (has_dot || scientific_notation) {
                return nullptr;
            }
            has_dot = true;
        }
        if (character_is_scientific(token_text[i])) {
            if (scientific_notation) {
                throw ParseError("Already found scientific notation", token->offset, true);
            }
            scientific_notation = true;
        }
        if (scientific_notation && (token_text[i] == '+' || token_text[i] == '-')) {
            continue;
        }
        if (!character_is_number(token_text[i])) {
            return nullptr;
        }
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::ATOM,
                     static_cast<uint32_t>(AtomKind::NUMBER_LITERAL), idx, pos);
}

Node* MatchState::match_string_literal() {
    const Token* token = current();
    if (!token) return nullptr;
    size_t start_idx = pos;
    auto string_info = get_special_string_info(token->text);
    bool allows_continuation =
        is_single_quoted_string_literal(token->text, string_info);
    if (!is_string_literal(*token, string_info)) {
        return nullptr;
    }
    ++pos;
    if (allows_continuation) {
        while (true) {
            const Token* next = current();
            if (!next) break;
            if (!next->preceded_by_newline) break;
            if (next->preceded_by_block_comment) break;
            if (next->type != TokenType::STRING_LITERAL) break;
            auto continuation_info = get_special_string_info(next->text);
            if (continuation_info.type != SpecialStringCharacter::STANDARD) break;
            if (!is_single_quoted_string_literal(next->text, continuation_info)) break;
            ++pos;
        }
    }
    return make_node(NodeKind::ATOM,
                     static_cast<uint32_t>(AtomKind::STRING_LITERAL), start_idx, pos);
}

Node* MatchState::match_dotted_name() {
    const Token* token = current();
    if (!token) return nullptr;
    size_t start_idx = pos;
    size_t start_offset = token->offset;
    std::string text;
    size_t end_offset = start_offset;
    size_t token_count = 0;
    while (true) {
        const Token* next = current();
        if (!next || next->offset != end_offset || !is_name_part(*next)) {
            break;
        }
        text += next->text;
        end_offset = next->offset + next->length;
        ++pos;
        ++token_count;
    }
    if (token_count == 0 || !is_dotted_name(text)) {
        pos = start_idx;
        return nullptr;
    }
    return make_node(NodeKind::ATOM,
                     static_cast<uint32_t>(AtomKind::DOTTED_NAME), start_idx, pos);
}

Node* MatchState::match_operator(bool all_operators) {
    const Token* token = current();
    if (!token) return nullptr;
    const auto& token_text = token->text;
    if (!all_operators && has_special_precedence(token_text)) {
        return nullptr;
    }
    for (char c : token_text) {
        if (!character_is_operator(c)) {
            return nullptr;
        }
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::ATOM, static_cast<uint32_t>(AtomKind::OPERATOR), idx,
                     pos);
}

Node* MatchState::match_end_of_input() {
    const Token* token = current();
    if (!token || token->type != TokenType::END_OF_INPUT) {
        return nullptr;
    }
    size_t idx = pos;
    ++pos;
    return make_node(NodeKind::ATOM, static_cast<uint32_t>(AtomKind::END_OF_INPUT), idx,
                     pos);
}

MemoResult MatchState::memo_lookup(uint32_t rule_id, size_t token_pos) {
    uint64_t key = (static_cast<uint64_t>(rule_id) << 32) |
                   static_cast<uint64_t>(token_pos);
    auto it = memo.find(key);
    if (it == memo.end()) {
        return MemoResult{};
    }
    return it->second;
}

void MatchState::memo_store(uint32_t rule_id, size_t token_pos, Node* node,
                            size_t end_pos) {
    uint64_t key = (static_cast<uint64_t>(rule_id) << 32) |
                   static_cast<uint64_t>(token_pos);
    memo[key] = MemoResult{true, node, end_pos};
}

}  // namespace dendro_peg

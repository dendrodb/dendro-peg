// Port of DuckDB v2.0.1 PEG tokenizer:
//   src/parser/peg/tokenizer/base_tokenizer.cpp
//   src/parser/peg/tokenizer/parser_tokenizer.cpp
//   src/parser/peg/matcher_token.hpp (token construction/flags)
// DuckDB is MIT licensed; see NOTICE and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

#include "dendro_peg/runtime.hpp"

#include <algorithm>
#include <cstring>

namespace dendro_peg {

namespace {

const ProfileConfig kProfileConfigs[] = {
    {DialectProfile::DUCKDB, "duckdb", false, false},
    {DialectProfile::SQLITE, "sqlite", true, true},
};

}  // namespace

ProfileConfig profile_config(DialectProfile profile) {
    return kProfileConfigs[static_cast<uint8_t>(profile)];
}

namespace {

inline bool is_newline(char c) { return c == '\n' || c == '\r'; }

inline bool is_space(char c) {
    return c == ' ' || c == '\t' || c == '\n' || c == '\v' || c == '\f' || c == '\r';
}

inline bool is_digit(char c) { return c >= '0' && c <= '9'; }

inline bool is_alpha(char c) {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z');
}

inline bool is_alnum(char c) { return is_alpha(c) || is_digit(c); }

inline bool string_util_is_operator(char c) {
    if (c == '_') return false;
    if (c >= '!' && c <= '/') return true;
    if (c >= ':' && c <= '@') return true;
    if (c >= '[' && c <= '`') return true;
    if (c >= '{' && c <= '~') return true;
    return false;
}

inline char lower_ascii(char c) {
    if (c >= 'A' && c <= 'Z') return static_cast<char>(c + ('a' - 'A'));
    return c;
}

inline uint8_t lower_byte(uint8_t c) {
    if (c >= 'A' && c <= 'Z') return static_cast<uint8_t>(c + ('a' - 'A'));
    return c;
}

bool is_single_byte_operator(char c) {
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

bool character_is_initial_number(char c) {
    if (c >= '0' && c <= '9') return true;
    return c == '.';
}

bool character_is_special_string_character(char c) {
    return c == 'N' || c == 'n' || c == 'X' || c == 'x' || c == 'E' || c == 'e' ||
           c == 'B' || c == 'b';
}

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

bool character_is_scientific(char c) { return c == 'e' || c == 'E'; }

bool character_is_control_flow(char c) {
    return c == '\'' || c == ';' || c == '"' || c == '.';
}

bool character_is_keyword(char c) {
    if (is_single_byte_operator(c)) return false;
    if (string_util_is_operator(c)) return false;
    if (is_space(c)) return false;
    if (character_is_control_flow(c)) return false;
    return true;
}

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

bool is_valid_dollar_tag_character(char c) {
    if (c >= 'A' && c <= 'Z') return true;
    if (c >= 'a' && c <= 'z') return true;
    if (c >= '0' && c <= '9') return true;
    if (c == '_') return true;
    if (static_cast<unsigned char>(c) >= static_cast<unsigned char>(0x80)) return true;
    return false;
}

enum class TokenizeState {
    STANDARD = 0,
    SINGLE_LINE_COMMENT,
    MULTI_LINE_COMMENT,
    QUOTED_IDENTIFIER,
    STRING_LITERAL,
    KEYWORD,
    NUMERIC,
    OPERATOR,
    DOLLAR_QUOTED_STRING
};

TokenType tokenize_state_to_type(TokenizeState state) {
    switch (state) {
    case TokenizeState::STANDARD:
        return TokenType::IDENTIFIER;
    case TokenizeState::SINGLE_LINE_COMMENT:
        return TokenType::COMMENT;
    case TokenizeState::MULTI_LINE_COMMENT:
        return TokenType::COMMENT;
    case TokenizeState::QUOTED_IDENTIFIER:
        return TokenType::IDENTIFIER;
    case TokenizeState::STRING_LITERAL:
        return TokenType::STRING_LITERAL;
    case TokenizeState::KEYWORD:
        return TokenType::KEYWORD;
    case TokenizeState::NUMERIC:
        return TokenType::NUMBER_LITERAL;
    case TokenizeState::OPERATOR:
        return TokenType::OPERATOR;
    case TokenizeState::DOLLAR_QUOTED_STRING:
        return TokenType::STRING_LITERAL;
    }
    throw std::logic_error("Unknown token type");
}

bool is_unterminated_state(TokenizeState state) {
    return state == TokenizeState::STRING_LITERAL ||
           state == TokenizeState::QUOTED_IDENTIFIER ||
           state == TokenizeState::DOLLAR_QUOTED_STRING;
}



size_t skip_tokenizer_bytes(const std::string& sql, size_t pos, char first, char second) {
    // Equivalent to DuckDB's SIMD-assisted SkipTokenizerBytes: scan until the
    // first occurrence of first/second, or the final byte of the input.
    size_t end = sql.size() - 1;
    while (pos < end && sql[pos] != first && sql[pos] != second) {
        ++pos;
    }
    return pos;
}

bool is_empty_quoted_identifier(const std::string& sql, size_t start, size_t end,
                                TokenType type) {
    if (type != TokenType::IDENTIFIER || end != start + 2) return false;
    return (sql[start] == '"' && sql[start + 1] == '"') ||
           (sql[start] == '`' && sql[start + 1] == '`') ||
           (sql[start] == '[' && sql[start + 1] == ']');
}

class ParserTokenizer {
public:
    ParserTokenizer(const std::string& sql_p, const GrammarSpec& spec_p,
                    DialectProfile profile_p = DialectProfile::DUCKDB)
        : sql(sql_p), spec(spec_p), profile(profile_p) {}

    // Lexer-profile bracket-token disambiguation: SQLite treats any `[ ... ]`
    // as a quoted identifier; DuckDB uses brackets for list/slice expressions.
    // In the SQLite superset profile we emit a bracket identifier unless the
    // content contains DuckDB list/slice punctuation (`,` or `:`), in which
    // case standard DuckDB bracket tokenization is kept.
    bool should_tokenize_bracket_identifier(size_t pos) const {
        if (!profile_config(profile).bracket_identifiers) return false;
        size_t idx = pos + 1;
        while (idx < sql.size() && sql[idx] != ']') ++idx;
        if (idx >= sql.size()) return true;
        // Empty brackets are DuckDB array bounds (`INT[]`), not identifiers.
        if (idx == pos + 1) return false;
        for (size_t j = pos + 1; j < idx; ++j) {
            if (sql[j] == ',' || sql[j] == ':') return false;
        }
        return true;
    }

    void push_token(size_t start, size_t end, TokenType type, bool unterminated = false) {
        if (type == TokenType::COMMENT && unterminated) {
            auto comment = sql.substr(start, end - start);
            throw ParseError("unterminated /* comment at or near \"" + comment + "\"", start);
        }
        if (is_empty_quoted_identifier(sql, start, end, type)) {
            throw ParseError("zero-length delimited identifier", start);
        }
        // TokenizerBehavior::PushToken
        if (type == TokenType::COMMENT) {
            if (end >= start + 2 && sql[start] == '/' && sql[start + 1] == '*') {
                has_block_comment = true;
                last_block_comment_position = start;
            }
            return;
        }
        if (start >= end) {
            return;
        }
        Token token;
        token.text = sql.substr(start, end - start);
        token.offset = start;
        token.length = end - start;
        token.type = type;
        token.unterminated = unterminated;
        tokens.push_back(token);
        if (tokens.size() < 2) {
            return;
        }
        auto& previous_token = tokens[tokens.size() - 2];
        auto previous_token_end = previous_token.offset + previous_token.length;
        if (has_block_comment && last_block_comment_position >= previous_token_end &&
            last_block_comment_position < start) {
            tokens.back().preceded_by_block_comment = true;
        }
        for (size_t pos = previous_token_end; pos < start; ++pos) {
            if (is_newline(sql[pos])) {
                tokens.back().preceded_by_newline = true;
                break;
            }
        }
    }

    void push_direct(const std::string& text, size_t offset, TokenType type) {
        Token token;
        token.text = text;
        token.offset = offset;
        token.length = text.size();
        token.type = type;
        tokens.push_back(token);
    }

    void on_statement_end(size_t pos) {
        // ParserTokenizerBehavior: always emit ';' as a TERMINATOR token.
        push_direct(";", pos, TokenType::TERMINATOR);
    }

    void on_last_token(TokenizeState state, std::string last_word, size_t last_pos) {
        switch (state) {
        case TokenizeState::STRING_LITERAL:
            throw ParseError("unterminated string literal", last_pos);
        case TokenizeState::QUOTED_IDENTIFIER:
            throw ParseError("unterminated quoted identifier", last_pos);
        default:
            break;
        }
        // TokenizerBehavior::OnLastToken
        if (last_word.empty()) {
            return;
        }
        if (state == TokenizeState::KEYWORD &&
            !is_keyword(last_word)) {
            state = TokenizeState::STANDARD;
        }
        bool is_unterminated = is_unterminated_state(state);
        // Direct emplace (does not run PushToken flags), matching upstream.
        push_direct(last_word, last_pos, tokenize_state_to_type(state));
        tokens.back().unterminated = is_unterminated;
    }

    bool is_keyword(const std::string& word) const {
        return lookup_literal(spec, word.data(), word.size()).is_keyword();
    }

    bool is_compound_colon_token(size_t pos, size_t& token_length) const {
        if (pos + 1 >= sql.size() || sql[pos] != ':') return false;
        if (sql[pos + 1] != ':' && sql[pos + 1] != '=') return false;
        token_length = 2;
        return true;
    }

    void push_operator_token(size_t start, size_t end) {
        size_t end_pos = end;
        bool has_special = false;
        for (size_t pos = start; pos < end_pos; ++pos) {
            char operator_char = sql[pos];
            if (operator_char == '~' || operator_char == '!' || operator_char == '@' ||
                operator_char == '#' || operator_char == '%' || operator_char == '^' ||
                operator_char == '&' || operator_char == '|' || operator_char == '`' ||
                operator_char == '?') {
                has_special = true;
                break;
            }
        }
        if (!has_special) {
            while (end_pos > start + 1 &&
                   (sql[end_pos - 1] == '+' || sql[end_pos - 1] == '-')) {
                --end_pos;
            }
        }
        push_token(start, end_pos, TokenType::OPERATOR);
        for (size_t pos = end_pos; pos < end; ++pos) {
            push_direct(std::string(1, sql[pos]), pos, TokenType::OPERATOR);
        }
    }

    bool tokenize_internal() {
        auto state = TokenizeState::STANDARD;
        size_t last_pos = 0;
        bool escape_string = false;
        char quoted_identifier_delimiter = '"';
        char quoted_identifier_close = '"';
        std::string dollar_quote_marker;
        size_t multi_line_comment_depth = 0;

        for (size_t i = 0; i < sql.size(); ++i) {
            char c = sql[i];
            switch (state) {
            case TokenizeState::STANDARD:
                if (c == '\'') {
                    state = TokenizeState::STRING_LITERAL;
                    last_pos = i;
                    escape_string = false;
                    break;
                }
                if (c == '"' || c == '`') {
                    state = TokenizeState::QUOTED_IDENTIFIER;
                    quoted_identifier_delimiter = c;
                    quoted_identifier_close = c;
                    last_pos = i;
                    break;
                }
                if (c == '[' && profile == DialectProfile::SQLITE &&
                    should_tokenize_bracket_identifier(i)) {
                    state = TokenizeState::QUOTED_IDENTIFIER;
                    quoted_identifier_delimiter = '[';
                    quoted_identifier_close = ']';
                    last_pos = i;
                    break;
                }
                if (c == ';') {
                    on_statement_end(i);
                    last_pos = i + 1;
                    break;
                }
                if (c == '$') {
                    if (i + 1 >= sql.size()) {
                        break;
                    }
                    if (sql[i + 1] >= '0' && sql[i + 1] <= '9') {
                        push_direct(std::string(1, c), i, TokenType::OPERATOR);
                        break;
                    }
                    last_pos = i;
                    size_t next_dollar = 0;
                    for (size_t idx = i + 1; idx < sql.size(); ++idx) {
                        if (sql[idx] == '$') {
                            next_dollar = idx;
                            break;
                        }
                        if (!is_valid_dollar_tag_character(sql[idx])) {
                            break;
                        }
                    }
                    if (next_dollar == 0) {
                        push_direct(std::string(1, c), i, TokenType::OPERATOR);
                        break;
                    }
                    state = TokenizeState::DOLLAR_QUOTED_STRING;
                    last_pos = i;
                    i = next_dollar;
                    if (i < sql.size()) {
                        size_t dollar_marker_start = last_pos + 1;
                        dollar_quote_marker =
                            sql.substr(dollar_marker_start, i - dollar_marker_start);
                    }
                    break;
                }
                if (c == '-' && i + 1 < sql.size() && sql[i + 1] == '-') {
                    ++i;
                    state = TokenizeState::SINGLE_LINE_COMMENT;
                    break;
                }
                if (c == '/' && i + 1 < sql.size() && sql[i + 1] == '*') {
                    ++i;
                    state = TokenizeState::MULTI_LINE_COMMENT;
                    multi_line_comment_depth = 1;
                    break;
                }
                if (is_space(c)) {
                    last_pos = i + 1;
                    break;
                }
                {
                    size_t token_length = 0;
                    if (is_compound_colon_token(i, token_length)) {
                        if (i + token_length < sql.size() &&
                            character_is_operator(sql[i + token_length])) {
                            state = TokenizeState::OPERATOR;
                            last_pos = i;
                            break;
                        }
                        push_direct(sql.substr(i, token_length), last_pos,
                                    TokenType::OPERATOR);
                        i += token_length - 1;
                        last_pos = i + 1;
                        break;
                    }
                }
                if (is_single_byte_operator(c)) {
                    push_direct(std::string(1, c), last_pos, TokenType::OPERATOR);
                    last_pos = i + 1;
                    break;
                }
                if (character_is_initial_number(c) &&
                    (c != '.' ||
                     (i + 1 < sql.size() && is_digit(sql[i + 1])))) {
                    state = TokenizeState::NUMERIC;
                    last_pos = i;
                    break;
                }
                if (c == '.') {
                    push_direct(".", last_pos, TokenType::OPERATOR);
                    last_pos = i + 1;
                    break;
                }
                if (character_is_special_string_character(c)) {
                    if (i + 1 < sql.size() && sql[i + 1] == '\'') {
                        state = TokenizeState::STRING_LITERAL;
                        last_pos = i;
                        if (c == 'E' || c == 'e') {
                            escape_string = true;
                        }
                        ++i;
                        break;
                    }
                }
                if (string_util_is_operator(c)) {
                    state = TokenizeState::OPERATOR;
                    last_pos = i;
                    break;
                }
                state = TokenizeState::KEYWORD;
                last_pos = i;
                break;

            case TokenizeState::NUMERIC:
                if (character_is_initial_number(c)) {
                    break;
                }
                if (c == '_' && is_digit(sql[i - 1]) && i + 1 < sql.size() &&
                    is_digit(sql[i + 1])) {
                    break;
                }
                if (character_is_scientific(c)) {
                    if (!character_is_scientific(sql[i - 1])) {
                        if (is_digit(sql[last_pos])) {
                            break;
                        }
                        if (is_digit(sql[i - 1])) {
                            break;
                        }
                    }
                }
                if (c == '+' || c == '-') {
                    if (character_is_scientific(sql[i - 1])) {
                        break;
                    }
                }
                while (!character_is_initial_number(sql[i - 1])) {
                    --i;
                }
                push_token(last_pos, i, TokenType::NUMBER_LITERAL);
                state = TokenizeState::STANDARD;
                last_pos = i;
                --i;
                break;

            case TokenizeState::OPERATOR:
                if (c == '-' && i + 1 < sql.size() && sql[i + 1] == '-') {
                    push_operator_token(last_pos, i);
                    state = TokenizeState::STANDARD;
                    last_pos = i;
                    --i;
                    break;
                }
                if (c == '/' && i + 1 < sql.size() && sql[i + 1] == '*') {
                    push_operator_token(last_pos, i);
                    state = TokenizeState::STANDARD;
                    last_pos = i;
                    --i;
                    break;
                }
                if (!character_is_operator(c)) {
                    push_operator_token(last_pos, i);
                    state = TokenizeState::STANDARD;
                    last_pos = i;
                    --i;
                }
                break;

            case TokenizeState::KEYWORD:
                if (c != '$' && !character_is_keyword(c)) {
                    auto word = sql.substr(last_pos, i - last_pos);
                    auto token_type = is_keyword(word) ? TokenType::KEYWORD
                                                       : TokenType::IDENTIFIER;
                    push_token(last_pos, i, token_type);
                    state = TokenizeState::STANDARD;
                    last_pos = i;
                    --i;
                }
                break;

            case TokenizeState::STRING_LITERAL:
                i = skip_tokenizer_bytes(sql, i, '\'', '\\');
                c = sql[i];
                if (c == '\\' && i + 1 < sql.size() && escape_string) {
                    ++i;
                    break;
                }
                if (c == '\'') {
                    if (i + 1 < sql.size() && sql[i + 1] == '\'') {
                        ++i;
                    } else {
                        push_token(last_pos, i + 1, TokenType::STRING_LITERAL);
                        last_pos = i + 1;
                        escape_string = false;
                        state = TokenizeState::STANDARD;
                    }
                }
                break;

            case TokenizeState::QUOTED_IDENTIFIER:
                i = skip_tokenizer_bytes(sql, i, quoted_identifier_close,
                                         quoted_identifier_close);
                c = sql[i];
                if (c == quoted_identifier_close) {
                    if (quoted_identifier_close == quoted_identifier_delimiter &&
                        i + 1 < sql.size() &&
                        sql[i + 1] == quoted_identifier_delimiter) {
                        ++i;
                    } else {
                        push_token(last_pos, i + 1, TokenType::IDENTIFIER);
                        last_pos = i + 1;
                        state = TokenizeState::STANDARD;
                    }
                }
                break;

            case TokenizeState::SINGLE_LINE_COMMENT:
                i = skip_tokenizer_bytes(sql, i, '\n', '\r');
                c = sql[i];
                if (c == '\n' || c == '\r') {
                    push_token(last_pos, i + 1, TokenType::COMMENT);
                    last_pos = i + 1;
                    state = TokenizeState::STANDARD;
                }
                break;

            case TokenizeState::MULTI_LINE_COMMENT:
                i = skip_tokenizer_bytes(sql, i, '/', '*');
                c = sql[i];
                if (c == '/' && i + 1 < sql.size() && sql[i + 1] == '*') {
                    ++i;
                    ++multi_line_comment_depth;
                } else if (c == '*' && i + 1 < sql.size() && sql[i + 1] == '/') {
                    ++i;
                    --multi_line_comment_depth;
                    if (multi_line_comment_depth == 0) {
                        push_token(last_pos, i + 1, TokenType::COMMENT);
                        last_pos = i + 1;
                        state = TokenizeState::STANDARD;
                    }
                }
                break;

            case TokenizeState::DOLLAR_QUOTED_STRING: {
                i = skip_tokenizer_bytes(sql, i, '$', '$');
                c = sql[i];
                if (c != '$') {
                    break;
                }
                if (i + 1 >= sql.size()) {
                    break;
                }
                size_t start = i + 1;
                size_t end = start;
                while (end < sql.size() && sql[end] != '$') {
                    ++end;
                }
                if (end >= sql.size()) {
                    break;
                }
                if (end - start != dollar_quote_marker.size()) {
                    break;
                }
                if (sql.compare(start, dollar_quote_marker.size(), dollar_quote_marker) !=
                    0) {
                    break;
                }
                push_token(last_pos, end + 1, TokenType::STRING_LITERAL);
                dollar_quote_marker.clear();
                state = TokenizeState::STANDARD;
                i = end;
                last_pos = i + 1;
                break;
            }
            }
        }

        switch (state) {
        case TokenizeState::SINGLE_LINE_COMMENT:
            push_token(last_pos, sql.size(), TokenType::COMMENT);
            return false;
        case TokenizeState::MULTI_LINE_COMMENT:
            push_token(last_pos, sql.size(), TokenType::COMMENT, true);
            return false;
        case TokenizeState::OPERATOR:
            push_operator_token(last_pos, sql.size());
            return true;
        case TokenizeState::DOLLAR_QUOTED_STRING:
            push_token(last_pos, sql.size(), TokenType::STRING_LITERAL, true);
            return false;
        default:
            break;
        }
        on_last_token(state, sql.substr(last_pos, sql.size() - last_pos), last_pos);
        return true;
    }

    const std::string& sql;
    const GrammarSpec& spec;
    DialectProfile profile;
    std::vector<Token> tokens;
    bool has_block_comment = false;
    size_t last_block_comment_position = 0;
};

}  // namespace

LiteralInfo lookup_literal(const GrammarSpec& spec, const char* data, size_t len) {
    if (len > spec.max_literal_length || spec.literal_count == 0) {
        return LiteralInfo{};
    }
    size_t lo = 0;
    size_t hi = spec.literal_count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        const auto& entry = spec.literals[mid];
        size_t min_len = std::min<size_t>(len, entry.text_len);
        int cmp = 0;
        for (size_t i = 0; i < min_len; ++i) {
            uint8_t a = lower_byte(static_cast<uint8_t>(data[i]));
            uint8_t b = static_cast<uint8_t>(entry.text[i]);
            if (a < b) {
                cmp = -1;
                break;
            }
            if (a > b) {
                cmp = 1;
                break;
            }
        }
        if (cmp == 0) {
            if (len < entry.text_len) {
                cmp = -1;
            } else if (len > entry.text_len) {
                cmp = 1;
            }
        }
        if (cmp == 0) {
            return LiteralInfo{entry.id, entry.flags};
        }
        if (cmp < 0) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    return LiteralInfo{};
}

std::vector<Token> tokenize_sql(const std::string& sql, const GrammarSpec& spec) {
    return tokenize_sql_with_profile(sql, spec, DialectProfile::DUCKDB);
}

std::vector<Token> tokenize_sql_with_profile(const std::string& sql, const GrammarSpec& spec,
                                             DialectProfile profile) {
    ParserTokenizer tokenizer(sql, spec, profile);
    tokenizer.tokenize_internal();
    tokenizer.push_direct("", sql.size(), TokenType::END_OF_INPUT);
    for (auto& token : tokenizer.tokens) {
        token.literal = lookup_literal(spec, token.text.data(), token.text.size());
    }
    return std::move(tokenizer.tokens);
}

}  // namespace dendro_peg

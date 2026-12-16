// dendro-peg C++ runtime (tokenizer + PEG recognizer + parse tree).
//
// Tokenizer and matcher semantics are ports of DuckDB v2.0.1 PEG parser
// sources (src/parser/peg/tokenizer/*, matcher/*, compiled_grammar.cpp),
// Copyright 2018-2026 Stichting DuckDB Foundation, MIT licensed.  See NOTICE
// and grammar/duckdb-v2.0.1/LICENSE-DUCKDB.

#pragma once

#include <cstddef>
#include <cstdint>
#include <deque>
#include <initializer_list>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <vector>

namespace dendro_peg {

struct ParseError : public std::runtime_error {
    size_t offset;
    bool syntax_error;
    ParseError(const std::string& message, size_t offset_p = 0, bool syntax = true)
        : std::runtime_error(message), offset(offset_p), syntax_error(syntax) {}
};

enum class TokenType : uint8_t {
    INVALID = 0,
    KEYWORD,
    STRING_LITERAL,
    NUMBER_LITERAL,
    OPERATOR,
    IDENTIFIER,
    COMMENT,
    TERMINATOR,
    END_OF_INPUT,
};

enum class SuggestionState : uint8_t {
    Variable,
    CatalogName,
    SchemaName,
    TableName,
    TypeName,
    ColumnName,
    FileName,
    ScalarFunctionName,
    TableFunctionName,
    PragmaName,
    SettingName,
    BareLabel,
};

/// Compile-time dialect profile for a generated parser.  The profile gates
/// only explicit lexical extensions and parser-stage semantic policies; syntax
/// acceptance is still driven by the generated PEG tables/overlays.
enum class DialectProfile : uint8_t {
    DUCKDB = 0,
    SQLITE = 1,
};

/// Explicit profile-gated lexer / parser-stage configuration table.  Mirrors
/// `PROFILE_CONFIGS` in crates/runtime/src/types.rs.
struct ProfileConfig {
    DialectProfile profile;
    const char* name;
    bool bracket_identifiers;
    bool sqlite_semantic_policy;
};

ProfileConfig profile_config(DialectProfile profile);

// Keyword category flag bits (must match crates/grammar/src/keyword.rs).
constexpr uint8_t KEYWORD_UNRESERVED = 1u << 0;
constexpr uint8_t KEYWORD_RESERVED = 1u << 1;
constexpr uint8_t KEYWORD_TYPE_FUNC = 1u << 2;
constexpr uint8_t KEYWORD_COL_NAME = 1u << 3;
constexpr uint8_t KEYWORD_TYPE_NAME = 1u << 4;
constexpr uint8_t KEYWORD_BARE_LABEL = 1u << 5;

struct LiteralInfo {
    uint16_t id = 0;
    uint8_t flags = 0;
    bool is_keyword() const { return flags != 0; }
    bool has_any_flags(uint8_t mask) const { return (flags & mask) != 0; }
    bool operator==(const LiteralInfo& other) const {
        return id == other.id && flags == other.flags;
    }
};

struct Token {
    TokenType type = TokenType::INVALID;
    std::string text;
    size_t offset = 0;
    size_t length = 0;
    bool unterminated = false;
    bool preceded_by_newline = false;
    bool preceded_by_block_comment = false;
    LiteralInfo literal;
};

/// Literal entry in generated table, sorted by canonical ASCII-lowercase text.
struct LiteralEntry {
    const char* text;
    uint16_t text_len;
    uint16_t id;
    uint8_t flags;
};

struct GrammarSpec {
    const LiteralEntry* literals;
    size_t literal_count;
    size_t max_literal_length;
    const char* const* rule_names;
    size_t rule_count;
};

enum class NodeKind : uint8_t {
    RULE,
    LITERAL,
    SEQUENCE,
    CHOICE,
    OPTIONAL,
    REPEAT,
    OPTIONAL_REPEAT,
    ATOM,
};

enum class AtomKind : uint16_t {
    LITERAL = 1,
    IDENTIFIER,
    RESERVED_IDENTIFIER,
    NUMBER_LITERAL,
    STRING_LITERAL,
    DOTTED_NAME,
    OPERATOR,
    END_OF_INPUT,
};

struct Node {
    NodeKind kind = NodeKind::RULE;
    uint32_t rule_id = 0;
    uint32_t aux = 0;  // rule: unused; choice: alternative index; atom: AtomKind
    size_t begin_tok = 0;
    size_t end_tok = 0;
    std::vector<Node*> children;
};

struct ParseOutcome {
    bool accepted = false;
    bool syntax_error = false;
    std::string message;
};

struct MemoResult {
    bool hit = false;
    Node* node = nullptr;
    size_t end_pos = 0;
};

class MatchState;

using RootMatcher = Node* (*)(MatchState&);

std::vector<Token> tokenize_sql(const std::string& sql, const GrammarSpec& spec);
std::vector<Token> tokenize_sql_with_profile(const std::string& sql, const GrammarSpec& spec,
                                             DialectProfile profile);
std::string normalize_sql(const std::string& sql);
LiteralInfo lookup_literal(const GrammarSpec& spec, const char* data, size_t len);

class MatchState {
public:
    MatchState(const GrammarSpec& spec_p, const std::vector<Token>& tokens_p,
               std::deque<Node>& pool_p, std::unordered_map<uint64_t, MemoResult>& memo_p,
               DialectProfile profile_p = DialectProfile::DUCKDB)
        : spec(spec_p), profile(profile_p), tokens(tokens_p), pool(pool_p), memo(memo_p), pos(0) {}

    const GrammarSpec& spec;
    DialectProfile profile;
    const std::vector<Token>& tokens;
    std::deque<Node>& pool;
    std::unordered_map<uint64_t, MemoResult>& memo;
    size_t pos;

    const Token* current() const {
        if (pos >= tokens.size()) {
            return nullptr;
        }
        return &tokens[pos];
    }

    Node* make_node(NodeKind kind, uint32_t aux, size_t begin_tok, size_t end_tok,
                    std::vector<Node*> children = {});
    Node* make_sequence(std::initializer_list<Node*> children);
    Node* make_choice(size_t alt_index, Node* child);
    Node* make_optional(Node* child);
    Node* make_repeat(const std::vector<Node*>& children);
    Node* make_optional_repeat(const std::vector<Node*>& children);
    Node* make_rule(uint32_t rule_id, Node* body, size_t begin_tok, size_t end_tok);

    // Atomic matchers (all restore pos on failure; return nullptr on failure).
    Node* match_literal(uint16_t literal_id);
    Node* match_literal_set(const uint16_t* ids, size_t count);
    Node* match_identifier(SuggestionState state);
    Node* match_reserved_identifier(SuggestionState state);
    Node* match_number_literal();
    Node* match_string_literal();
    Node* match_dotted_name();
    Node* match_operator(bool all_operators);
    Node* match_end_of_input();

    MemoResult memo_lookup(uint32_t rule_id, size_t token_pos);
    void memo_store(uint32_t rule_id, size_t token_pos, Node* node, size_t end_pos);

    // Parse-tree inspection helpers used by semantic checks.
    static const Node* flat_child(const Node* rule_or_expr);
};

/// Runs normalization + tokenization + generated grammar matcher + DuckDB
/// parser-stage semantic validation.
ParseOutcome parse(const GrammarSpec& spec, const std::string& sql, RootMatcher root,
                   const char* grammar_name = "duckdb-v2.0.1");
ParseOutcome parse_with_profile(const GrammarSpec& spec, const std::string& sql,
                                RootMatcher root, const char* grammar_name,
                                DialectProfile profile);

/// Semantic validation mirroring DuckDB v2.0.1 PEGTransformer ParserExceptions
/// that are observable as "Parser Error" in the CLI.  Defined in checks.cpp.
///
/// Returns true when accepted; on rejection fills error_message.
bool validate_semantics(const GrammarSpec& spec, const std::vector<Token>& tokens,
                        const Node* root, std::string& error_message);
bool validate_semantics_with_profile(const GrammarSpec& spec,
                                     const std::vector<Token>& tokens, const Node* root,
                                     std::string& error_message, DialectProfile profile);

// Helpers shared with checks.cpp.
const Token* node_first_token(const Node* node, const std::vector<Token>& tokens);
std::string node_text_span(const Node* node, const std::vector<Token>& tokens);
std::vector<const Node*> collect_rule_nodes(const Node* node, uint32_t rule_id);
const Node* find_first_rule(const Node* node, uint32_t rule_id);
uint32_t find_rule_id(const GrammarSpec& spec, const char* name);

}  // namespace dendro_peg

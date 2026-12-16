// Port of DuckDB v2.0.1 Parser::NormalizeSQLString / StripUnicodeSpaces
// (src/parser/parser.cpp), including UTF-8 validation (utf8proc behavior
// reproduced with a local UTF-8 validator).  DuckDB is MIT licensed.

#include "dendro_peg/runtime.hpp"

#include <cstring>

namespace dendro_peg {

namespace {

enum class Utf8Status { ASCII, NON_ASCII, INVALID };

struct Utf8Result {
    Utf8Status status;
    size_t invalid_pos;
    bool byte_mismatch;
};

Utf8Result validate_utf8(const std::string& s) {
    const auto* data = reinterpret_cast<const unsigned char*>(s.data());
    size_t n = s.size();
    size_t i = 0;
    bool non_ascii = false;
    while (i < n) {
        unsigned char c = data[i];
        if (c < 0x80) {
            ++i;
            continue;
        }
        non_ascii = true;
        size_t start = i;
        size_t need = 0;
        uint32_t codepoint = 0;
        if ((c & 0xE0) == 0xC0) {
            need = 1;
            codepoint = c & 0x1F;
            if (codepoint < 2) {
                return {Utf8Status::INVALID, start, false};  // overlong
            }
        } else if ((c & 0xF0) == 0xE0) {
            need = 2;
            codepoint = c & 0x0F;
        } else if ((c & 0xF8) == 0xF0) {
            need = 3;
            codepoint = c & 0x07;
        } else {
            return {Utf8Status::INVALID, start, true};
        }
        if (i + need >= n) {
            return {Utf8Status::INVALID, start, true};
        }
        for (size_t k = 1; k <= need; ++k) {
            unsigned char cc = data[i + k];
            if ((cc & 0xC0) != 0x80) {
                return {Utf8Status::INVALID, i + k, true};
            }
            codepoint = (codepoint << 6) | (cc & 0x3F);
        }
        static const uint32_t min_cp[4] = {0, 0x80, 0x800, 0x10000};
        if (codepoint < min_cp[need]) {
            return {Utf8Status::INVALID, start, false};  // overlong
        }
        if (codepoint >= 0xD800 && codepoint <= 0xDFFF) {
            return {Utf8Status::INVALID, start, false};  // surrogate
        }
        if (codepoint > 0x10FFFF) {
            return {Utf8Status::INVALID, start, false};
        }
        i += need + 1;
    }
    return {non_ascii ? Utf8Status::NON_ASCII : Utf8Status::ASCII, 0, false};
}

bool is_valid_dollar_tag_first(unsigned char c) {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_' || c >= 0x80;
}

bool is_valid_dollar_tag_subsequent(unsigned char c) {
    return is_valid_dollar_tag_first(c) || (c >= '0' && c <= '9');
}

struct UnicodeSpace {
    size_t pos;
    size_t bytes;
};

bool replace_unicode_spaces(const std::string& query, std::string& new_query,
                            const std::vector<UnicodeSpace>& unicode_spaces) {
    if (unicode_spaces.empty()) {
        return false;
    }
    size_t prev = 0;
    for (const auto& usp : unicode_spaces) {
        new_query += query.substr(prev, usp.pos - prev);
        new_query.append(usp.bytes, ' ');
        prev = usp.pos + usp.bytes;
    }
    new_query += query.substr(prev, query.size() - prev);
    return true;
}

bool strip_unicode_spaces(const std::string& query_str, std::string& new_query) {
    const size_t NBSP_LEN = 2;
    const size_t USP_LEN = 3;
    size_t pos = 0;
    unsigned char quote = 0;
    std::string dollar_quote_tag;
    std::vector<UnicodeSpace> unicode_spaces;
    const auto* query = reinterpret_cast<const unsigned char*>(query_str.data());
    const size_t qsize = query_str.size();

regular:
    for (; pos + 2 < qsize; pos++) {
        if (query[pos] == 0xC2) {
            if (query[pos + 1] == 0xA0) {
                unicode_spaces.push_back({pos, NBSP_LEN});
            }
        }
        if (query[pos] == 0xE2) {
            if (query[pos + 1] == 0x80) {
                if (query[pos + 2] >= 0x80 && query[pos + 2] <= 0x8B) {
                    unicode_spaces.push_back({pos, USP_LEN});
                } else if (query[pos + 2] == 0xAF) {
                    unicode_spaces.push_back({pos, USP_LEN});
                }
            } else if (query[pos + 1] == 0x81) {
                if (query[pos + 2] == 0x9F) {
                    unicode_spaces.push_back({pos, USP_LEN});
                } else if (query[pos + 2] == 0xA0) {
                    unicode_spaces.push_back({pos, USP_LEN});
                }
            }
        } else if (query[pos] == 0xE3) {
            if (query[pos + 1] == 0x80 && query[pos + 2] == 0x80) {
                unicode_spaces.push_back({pos, USP_LEN});
            }
        } else if (query[pos] == 0xEF) {
            if (query[pos + 1] == 0xBB && query[pos + 2] == 0xBF) {
                unicode_spaces.push_back({pos, USP_LEN});
            }
        } else if (query[pos] == '"' || query[pos] == '\'') {
            quote = query[pos];
            pos++;
            goto in_quotes;
        } else if (query[pos] == '$' &&
                   (query[pos + 1] == '$' ||
                    is_valid_dollar_tag_first(query[pos + 1]))) {
            {
                auto start = ++pos;
                for (; pos + 2 < qsize; pos++) {
                    if (query[pos] == '$') {
                        dollar_quote_tag = query_str.substr(start, pos - start);
                        goto in_dollar_quotes;
                    }
                    if (!is_valid_dollar_tag_subsequent(query[pos])) {
                        goto regular;
                    }
                }
                goto end;
            }
        } else if (query[pos] == '-' && query[pos + 1] == '-') {
            goto in_comment;
        }
    }
    goto end;
in_quotes:
    for (; pos + 1 < qsize; pos++) {
        if (query[pos] == quote) {
            if (query[pos + 1] == quote) {
                pos++;
                continue;
            }
            pos++;
            goto regular;
        }
    }
    goto end;
in_dollar_quotes:
    for (; pos + 2 < qsize; pos++) {
        if (query[pos] == '$' &&
            qsize - (pos + 1) >= dollar_quote_tag.size() + 1 &&
            query[pos + dollar_quote_tag.size() + 1] == '$' &&
            std::memcmp(&query[pos + 1], dollar_quote_tag.data(),
                        dollar_quote_tag.size()) == 0) {
            pos += dollar_quote_tag.size() + 1;
            goto regular;
        }
    }
    goto end;
in_comment:
    for (; pos < qsize; pos++) {
        if (query[pos] == '\n' || query[pos] == '\r') {
            goto regular;
        }
    }
    goto end;
end:
    return replace_unicode_spaces(query_str, new_query, unicode_spaces);
}

}  // namespace

std::string normalize_sql(const std::string& sql) {
    auto result = validate_utf8(sql);
    if (result.status == Utf8Status::INVALID) {
        const char* reason = result.byte_mismatch ? "byte sequence mismatch" : "invalid unicode";
        throw ParseError(std::string("Invalid UTF-8 in query (") + reason + ")", result.invalid_pos);
    }
    if (result.status == Utf8Status::ASCII) {
        return sql;
    }
    std::string normalized;
    if (strip_unicode_spaces(sql, normalized)) {
        return normalized;
    }
    return sql;
}

}  // namespace dendro_peg

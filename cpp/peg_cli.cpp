// Minimal CLI driver for the generated C++ parser.
//
// Modes:
//   peg-cli --query "SQL"       single query; exit 0 accept, 1 reject, prints ACCEPT/PARSE_ERROR
//   peg-cli --stdin            each input line is one query; prints ACCEPT or PARSE_ERROR
//   peg-cli --stdin-verbose    each input line; prints ACCEPT or PARSE_ERROR<TAB>message
//
// Lines are read without trailing \r/\n; blank lines are still parsed (like
// DuckDB's Parser::ParseQuery on an empty string).

#include "duckdb_peg_parser.hpp"

#include <iostream>
#include <string>

static int run_one(const std::string& sql, bool verbose) {
    auto result = dendro_peg_generated::parse_sql(sql);
    if (result.accepted) {
        std::cout << "ACCEPT\n";
        return 0;
    }
    if (verbose) {
        std::cout << "PARSE_ERROR\t" << result.message << "\n";
    } else {
        std::cout << "PARSE_ERROR\n";
    }
    return 1;
}

int main(int argc, char** argv) {
    std::ios::sync_with_stdio(false);
    if (argc == 3 && std::string(argv[1]) == "--query") {
        return run_one(argv[2], false);
    }
    if (argc == 2 && std::string(argv[1]) == "--stdin") {
        std::string line;
        while (std::getline(std::cin, line)) {
            if (!line.empty() && line.back() == '\r') line.pop_back();
            run_one(line, false);
        }
        return 0;
    }
    if (argc == 2 && std::string(argv[1]) == "--stdin-verbose") {
        std::string line;
        while (std::getline(std::cin, line)) {
            if (!line.empty() && line.back() == '\r') line.pop_back();
            run_one(line, true);
        }
        return 0;
    }
    if (argc == 2 && std::string(argv[1]) == "--version") {
        std::cout << "dendro-peg cpp parser (DuckDB v2.0.1 grammar)\n";
        return 0;
    }
    std::cerr << "usage: peg-cli --query SQL | --stdin | --stdin-verbose\n";
    return 2;
}

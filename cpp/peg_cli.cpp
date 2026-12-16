// Minimal CLI driver for the generated C++ parsers (duckdb + sqlite profiles).
//
// Modes:
//   peg-cli [--profile duckdb|sqlite] --query "SQL"
//       single query; exit 0 accept, 1 reject, prints ACCEPT/PARSE_ERROR
//   peg-cli [--profile duckdb|sqlite] --stdin
//       each input line is one query; prints ACCEPT or PARSE_ERROR
//   peg-cli [--profile duckdb|sqlite] --stdin-verbose
//       each input line; prints ACCEPT or PARSE_ERROR<TAB>message
//
// Lines are read without trailing \r/\n; blank lines are still parsed (like
// DuckDB's Parser::ParseQuery on an empty string).  The default profile is
// duckdb (CLI-parity DuckDB v2.0.1); --profile sqlite selects the generated
// SQLite superset parser.

#include "duckdb_peg_parser.hpp"
#include "../generated/duckdb-v2.0.1-sqlite/duckdb_peg_parser.hpp"

#include <iostream>
#include <string>
#include <vector>

enum class CliProfile { DuckDb, Sqlite };

static dendro_peg::ParseOutcome parse_for_profile(CliProfile profile, const std::string& sql) {
    if (profile == CliProfile::Sqlite) {
        return dendro_peg_generated_sqlite::parse_sql(sql);
    }
    return dendro_peg_generated::parse_sql(sql);
}

static int run_one(const std::string& sql, bool verbose, CliProfile profile) {
    auto result = parse_for_profile(profile, sql);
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
    CliProfile profile = CliProfile::DuckDb;
    std::vector<std::string> args;
    for (int i = 1; i < argc; ++i) {
        std::string arg = argv[i];
        if (arg == "--profile") {
            if (i + 1 >= argc) {
                std::cerr << "missing value for --profile\n";
                return 2;
            }
            std::string value = argv[++i];
            if (value == "duckdb") {
                profile = CliProfile::DuckDb;
            } else if (value == "sqlite") {
                profile = CliProfile::Sqlite;
            } else {
                std::cerr << "unknown profile '" << value << "'\n";
                return 2;
            }
        } else if (arg.rfind("--profile=", 0) == 0) {
            std::string value = arg.substr(10);
            if (value == "duckdb") {
                profile = CliProfile::DuckDb;
            } else if (value == "sqlite") {
                profile = CliProfile::Sqlite;
            } else {
                std::cerr << "unknown profile '" << value << "'\n";
                return 2;
            }
        } else {
            args.push_back(arg);
        }
    }
    if (args.size() == 2 && args[0] == "--query") {
        return run_one(args[1], false, profile);
    }
    if (args.size() == 1 && args[0] == "--stdin") {
        std::string line;
        while (std::getline(std::cin, line)) {
            if (!line.empty() && line.back() == '\r') line.pop_back();
            run_one(line, false, profile);
        }
        return 0;
    }
    if (args.size() == 1 && args[0] == "--stdin-verbose") {
        std::string line;
        while (std::getline(std::cin, line)) {
            if (!line.empty() && line.back() == '\r') line.pop_back();
            run_one(line, true, profile);
        }
        return 0;
    }
    if (args.size() == 1 && args[0] == "--version") {
        std::cout << "dendro-peg cpp parser (DuckDB v2.0.1 grammar, profile "
                  << (profile == CliProfile::Sqlite ? "sqlite" : "duckdb") << ")\n";
        return 0;
    }
    std::cerr << "usage: peg-cli [--profile duckdb|sqlite] --query SQL | --stdin | --stdin-verbose\n";
    return 2;
}

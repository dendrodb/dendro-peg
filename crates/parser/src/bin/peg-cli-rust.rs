// Minimal CLI driver for the generated Rust parsers (mirrors cpp/peg_cli.cpp).
//
// Modes:
//   peg-cli-rust [--profile duckdb|sqlite] --query "SQL"
//   peg-cli-rust [--profile duckdb|sqlite] --stdin
//   peg-cli-rust [--profile duckdb|sqlite] --stdin-verbose
//
// Lines are read as raw bytes; trailing \n then \r are stripped. Invalid UTF-8
// is rejected by the runtime's UTF-8 validation, matching the C++ driver.
// Default profile is duckdb; --profile sqlite selects the SQLite superset.

use dendro_peg_rust_parser::{parse_sql_bytes, parse_sql_bytes_sqlite};
use std::io::{self, BufRead, BufWriter, Write};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CliProfile {
    DuckDb,
    Sqlite,
}

fn parse_one(sql: &[u8], profile: CliProfile) -> dendro_peg_rust_parser::ParseOutcome {
    if profile == CliProfile::Sqlite {
        parse_sql_bytes_sqlite(sql)
    } else {
        parse_sql_bytes(sql)
    }
}

fn run_one(sql: &[u8], verbose: bool, profile: CliProfile, out: &mut impl Write) -> bool {
    let result = parse_one(sql, profile);
    if result.accepted {
        let _ = writeln!(out, "ACCEPT");
        true
    } else {
        if verbose {
            let _ = writeln!(out, "PARSE_ERROR\t{}", result.message);
        } else {
            let _ = writeln!(out, "PARSE_ERROR");
        }
        false
    }
}

fn stdin_loop(verbose: bool, profile: CliProfile, out: &mut impl Write) {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut buf: Vec<u8> = Vec::new();
    loop {
        buf.clear();
        match input.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                eprintln!("error reading stdin: {}", err);
                std::process::exit(2);
            }
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        run_one(&buf, verbose, profile, out);
    }
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut profile = CliProfile::DuckDb;
    let mut args: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        if arg == "--profile" {
            if i + 1 >= raw_args.len() {
                eprintln!("missing value for --profile");
                std::process::exit(2);
            }
            let value = &raw_args[i + 1];
            if value == "duckdb" {
                profile = CliProfile::DuckDb;
            } else if value == "sqlite" {
                profile = CliProfile::Sqlite;
            } else {
                eprintln!("unknown profile '{}'", value);
                std::process::exit(2);
            }
            i += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--profile=") {
            if value == "duckdb" {
                profile = CliProfile::DuckDb;
            } else if value == "sqlite" {
                profile = CliProfile::Sqlite;
            } else {
                eprintln!("unknown profile '{}'", value);
                std::process::exit(2);
            }
            i += 1;
            continue;
        }
        args.push(arg.clone());
        i += 1;
    }
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if args.len() == 2 && args[0] == "--query" {
        let accepted = run_one(args[1].as_bytes(), false, profile, &mut out);
        let _ = out.flush();
        if !accepted {
            std::process::exit(1);
        }
        return;
    }
    if args.len() == 1 && args[0] == "--stdin" {
        stdin_loop(false, profile, &mut out);
        let _ = out.flush();
        return;
    }
    if args.len() == 1 && args[0] == "--stdin-verbose" {
        stdin_loop(true, profile, &mut out);
        let _ = out.flush();
        return;
    }
    if args.len() == 1 && args[0] == "--version" {
        let _ = writeln!(
            out,
            "dendro-peg rust parser (DuckDB v2.0.1 grammar, profile {})",
            if profile == CliProfile::Sqlite {
                "sqlite"
            } else {
                "duckdb"
            }
        );
        let _ = out.flush();
        return;
    }
    eprintln!(
        "usage: peg-cli-rust [--profile duckdb|sqlite] --query SQL | --stdin | --stdin-verbose"
    );
    std::process::exit(2);
}

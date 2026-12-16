// Minimal CLI driver for the generated Rust parser (mirrors cpp/peg_cli.cpp).
//
// Modes:
//   peg-cli-rust --query "SQL"       single query; exit 0 accept, 1 reject, prints ACCEPT/PARSE_ERROR
//   peg-cli-rust --stdin             each input line is one query; prints ACCEPT or PARSE_ERROR
//   peg-cli-rust --stdin-verbose     each input line; prints ACCEPT or PARSE_ERROR<TAB>message
//
// Lines are read as raw bytes; trailing \n then \r are stripped. Invalid UTF-8
// is rejected by the runtime's UTF-8 validation, matching the C++ driver.

use dendro_peg_rust_parser::parse_sql_bytes;
use std::io::{self, BufRead, BufWriter, Write};

fn run_one(sql: &[u8], verbose: bool, out: &mut impl Write) -> bool {
    let result = parse_sql_bytes(sql);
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    if args.len() == 3 && args[1] == "--query" {
        let accepted = run_one(args[2].as_bytes(), false, &mut out);
        let _ = out.flush();
        if !accepted {
            std::process::exit(1);
        }
        return;
    }
    if args.len() == 2 && args[1] == "--stdin" {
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
            run_one(&buf, false, &mut out);
        }
        let _ = out.flush();
        return;
    }
    if args.len() == 2 && args[1] == "--stdin-verbose" {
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
            run_one(&buf, true, &mut out);
        }
        let _ = out.flush();
        return;
    }
    if args.len() == 2 && args[1] == "--version" {
        let _ = writeln!(out, "dendro-peg rust parser (DuckDB v2.0.1 grammar)");
        let _ = out.flush();
        return;
    }
    eprintln!("usage: peg-cli-rust --query SQL | --stdin | --stdin-verbose");
    std::process::exit(2);
}

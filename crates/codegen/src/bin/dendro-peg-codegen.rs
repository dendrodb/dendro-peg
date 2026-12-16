use dendro_peg_codegen::{generate_with_profile, BackendKind, CodegenProfile};
use dendro_peg_grammar::{load_vendor_with_overlay_dirs, GrammarError};
use std::path::PathBuf;

struct Args {
    grammar: PathBuf,
    out: PathBuf,
    overlays: Vec<PathBuf>,
    backend: BackendKind,
    profile: CodegenProfile,
    check: bool,
    quiet: bool,
}

fn usage() -> String {
    "usage: dendro-peg-codegen [--grammar DIR] [--out DIR] [--overlay DIR]\n\
     \x20                        [--backend cpp|rust] [--profile duckdb|sqlite]\n\
     \x20                        [--check] [--quiet]\n\
     --overlay DIR may be repeated (applied in overlay filename order).\n\
     defaults: --grammar grammar/duckdb-v2.0.1 --out generated/duckdb-v2.0.1 --backend cpp\n\
     \x20          --profile duckdb\n\
     DuckDB CLI-parity regeneration: --overlay grammar/cli-shell\n\
     SQLite superset regeneration: --overlay grammar/cli-shell --overlay grammar/overlays --profile sqlite\n"
        .to_string()
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        grammar: PathBuf::from("grammar/duckdb-v2.0.1"),
        out: PathBuf::from("generated/duckdb-v2.0.1"),
        overlays: Vec::new(),
        backend: BackendKind::Cpp,
        profile: CodegenProfile::DuckDb,
        check: false,
        quiet: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--grammar" => {
                args.grammar = PathBuf::from(
                    it.next().ok_or_else(|| "missing value for --grammar".to_string())?,
                );
            }
            "--out" => {
                args.out = PathBuf::from(
                    it.next().ok_or_else(|| "missing value for --out".to_string())?,
                );
            }
            "--overlay" => {
                args.overlays.push(PathBuf::from(
                    it.next().ok_or_else(|| "missing value for --overlay".to_string())?,
                ));
            }
            "--backend" => {
                let value = it.next().ok_or_else(|| "missing value for --backend".to_string())?;
                args.backend = match value.as_str() {
                    "cpp" => BackendKind::Cpp,
                    "rust" => BackendKind::Rust,
                    other => return Err(format!("unknown backend '{}'", other)),
                };
            }
            "--profile" => {
                let value = it.next().ok_or_else(|| "missing value for --profile".to_string())?;
                args.profile = CodegenProfile::parse_name(&value)
                    .ok_or_else(|| format!("unknown profile '{}'", value))?;
            }
            "--check" => args.check = true,
            "--quiet" => args.quiet = true,
            "--help" | "-h" => {
                print!("{}", usage());
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument '{}'", other)),
        }
    }
    Ok(args)
}

fn run(args: Args) -> Result<(), GrammarError> {
    let loaded = load_vendor_with_overlay_dirs(&args.grammar, &args.overlays)?;
    if !args.quiet {
        for warning in &loaded.warnings {
            eprintln!("{}", warning);
        }
    }
    if args.check {
        // Generate into a temporary directory and compare byte-for-byte.
        let tmp = std::env::temp_dir().join(format!(
            "dendro-peg-codegen-check-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| {
            GrammarError::new(format!("failed to create {}: {}", tmp.display(), e))
        })?;
        let result = (|| -> Result<(), GrammarError> {
            generate_with_profile(args.backend, args.profile, &loaded, &tmp)?;
            let mut mismatches = Vec::new();
            let mut entries: Vec<_> = std::fs::read_dir(&tmp)
                .map_err(|e| GrammarError::new(e.to_string()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .collect();
            entries.sort();
            for path in entries {
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let expected = std::fs::read(&path).map_err(|e| GrammarError::new(e.to_string()))?;
                let target = args.out.join(name);
                let actual = std::fs::read(&target).ok();
                if actual.as_deref() != Some(expected.as_slice()) {
                    mismatches.push(name.to_string());
                }
            }
            if !mismatches.is_empty() {
                return Err(GrammarError::new(format!(
                    "generated files differ from {}: {}",
                    args.out.display(),
                    mismatches.join(", ")
                )));
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        result?;
        if !args.quiet {
            eprintln!("generated files are up to date");
        }
        return Ok(());
    }
    generate_with_profile(args.backend, args.profile, &loaded, &args.out)?;
    if !args.quiet {
        eprintln!("wrote generated files to {}", args.out.display());
    }
    Ok(())
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {}\n{}", err, usage());
            std::process::exit(2);
        }
    };
    if let Err(err) = run(args) {
        eprintln!("error: {}", err);
        std::process::exit(1);
    }
}

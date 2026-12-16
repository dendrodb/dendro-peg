#!/usr/bin/env python3
"""Verify the SQLite superset profile (C++ + Rust backends) against the
SQLite 3.50.4 corpus/oracle, the DuckDB feature smoke corpus, and the DuckDB
v2.0.1 CLI baseline.

What is checked:
  1. SQLite corpus (compat 2234 + regress 2397 = 4631 statements):
       - 4624 SQLite-legal rows must all be ACCEPTed (gap 0);
       - 7 SQLite syntax-error rows must all be REJECTed.
  2. DuckDB feature smoke (156 statements): all ACCEPTed by both sqlite
     profile parsers (SQLite superset of DuckDB syntax).
  3. DuckDB CLI-parity baseline: default duckdb profile parsers (C++ and Rust)
     match unmodified DuckDB v2.0.1 CLI ('Parser Error:' classification) on
     the 4628-statement fidelity corpus + 156 smoke with zero mismatches.
  4. Baseline gap resolution: among the 789 rows rejected by DuckDB on the
     4628 corpus, all 785 SQLite-legal rows are accepted by the sqlite
     profile, while the 4 SQLite syntax-error rows stay rejected; residual
     legal gap = 0.
  5. Cross-backend parity between C++ and Rust sqlite profile verbose output
     (accept/reject and messages) over all 4631 corpus + 156 smoke rows.

Reports written (default reports/):
  reports/sqlite_superset_cpp.json
  reports/sqlite_superset_rust.json
  reports/sqlite_superset_4628.json   (combined summary, both backends)

Usage:
  python3 -I scripts/verify_sqlite_superset.py [--jobs 12] \
      [--corpus-dir DIR] [--duckdb-bin PATH] \
      [--cpp-cli build/peg-cli] [--rust-cli build/peg-cli-rust] \
      [--smoke tests/duckdb_feature_smoke.txt] [--report-dir reports] \
      [--skip-baseline] [--skip-parity]

Build the parsers first with scripts/build_cpp.sh / scripts/build_rust.sh (or
pass --build-cpp / --build-rust).  The CLIs are invoked with
`--profile duckdb|sqlite --stdin` / `--stdin-verbose`.
"""

import argparse
import concurrent.futures
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def default_corpus_dir() -> Path:
    root = Path(__file__).resolve().parent.parent
    candidates = [
        root.parent / "dendro-parse" / "tests" / "corpus",
        root.parent / "dendro-db" / "dendro-parse" / "tests" / "corpus",
    ]
    for candidate in candidates:
        if (candidate / "sqlite_compat.txt").exists():
            return candidate
    return candidates[0]


def load_sqlite_corpus(corpus_dir: Path):
    """Returns all compat+regress rows with their SQLite 3.50.4 verdict."""
    items = []
    oracle_path = corpus_dir / "sqlite_oracle.json"
    compat_oracle = {}
    if oracle_path.exists():
        oracle = json.loads(oracle_path.read_text(encoding="utf-8"))
        for st in oracle.get("statements", []):
            compat_oracle[st["sql"]] = {
                "verdict": st.get("verdict", ""),
                "message": st.get("message", ""),
            }
    for raw in (corpus_dir / "sqlite_compat.txt").read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        sql = line
        file_name = "sqlite_compat.txt"
        if " # " in line:
            sql, file_name = line.rsplit(" # ", 1)
            sql = sql.strip()
            file_name = file_name.strip()
        meta = compat_oracle.get(sql, {})
        items.append(
            {
                "source": "compat",
                "file": file_name,
                "sql": sql,
                "sqlite_verdict": meta.get("verdict", ""),
                "sqlite_message": meta.get("message", ""),
            }
        )
    regress_path = corpus_dir / "sqlite_regress_sample.json"
    data = json.loads(regress_path.read_text(encoding="utf-8"))
    for st in data.get("statements", []):
        items.append(
            {
                "source": "regress",
                "file": st.get("file", ""),
                "sql": st["sql"],
                "sqlite_verdict": st.get("verdict", ""),
                "sqlite_message": st.get("message", ""),
            }
        )
    return items


def load_smoke(path: Path):
    items = []
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.rstrip()
        if not line or line.lstrip().startswith("#"):
            continue
        items.append({"source": "smoke", "file": path.name, "sql": line})
    return items


def run_cli(sqls, cli, profile, verbose=False):
    if not sqls:
        return []
    for sql in sqls:
        if "\n" in sql or "\r" in sql:
            raise SystemExit("line-oriented corpus contains embedded newline")
    inp = "\n".join(sqls) + "\n"
    mode = "--stdin-verbose" if verbose else "--stdin"
    proc = subprocess.run(
        [str(cli), "--profile", profile, mode],
        input=inp,
        capture_output=True,
        text=True,
        timeout=180,
    )
    if proc.returncode != 0:
        raise SystemExit(
            f"{cli} --profile {profile} {mode} failed with {proc.returncode}: {proc.stderr[:500]}"
        )
    lines = proc.stdout.splitlines()
    if len(lines) != len(sqls):
        raise SystemExit(
            f"{cli} output line count {len(lines)} != input count {len(sqls)}"
        )
    if verbose:
        return lines
    return [line.strip() != "ACCEPT" for line in lines]


def run_duckdb_one(index, sql, duckdb_bin, cwd):
    try:
        proc = subprocess.run(
            [duckdb_bin, "-c", sql],
            capture_output=True,
            text=True,
            timeout=30,
            cwd=cwd,
        )
        parser_rejected = "Parser Error:" in (proc.stderr or "")
        first_error = ""
        if parser_rejected:
            for line in proc.stderr.splitlines():
                if "Parser Error:" in line:
                    first_error = line.strip()
                    break
        return index, parser_rejected, first_error
    except subprocess.TimeoutExpired:
        return index, True, "Parser Error: timeout"


def run_duckdb_batch(sqls, duckdb_bin, jobs):
    results = [None] * len(sqls)
    errors = [""] * len(sqls)
    with tempfile.TemporaryDirectory(prefix="dendro-peg-sqlite-superset-") as tmpdir:
        with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
            futures = [
                pool.submit(run_duckdb_one, i, sql, duckdb_bin, tmpdir)
                for i, sql in enumerate(sqls)
            ]
            for fut in concurrent.futures.as_completed(futures):
                idx, rejected, err = fut.result()
                results[idx] = rejected
                errors[idx] = err
    return results, errors


def summarize_sqlite(items, rejected_by_backend, elapsed):
    legal_total = sum(1 for it in items if it["sqlite_verdict"] != "syntax-error")
    invalid_total = sum(1 for it in items if it["sqlite_verdict"] == "syntax-error")
    out = {}
    for backend, rejected in rejected_by_backend.items():
        accepted = [not r for r in rejected]
        legal_rejected = [
            it
            for it, r in zip(items, rejected)
            if it["sqlite_verdict"] != "syntax-error" and r
        ]
        invalid_accepted = [
            it
            for it, r in zip(items, rejected)
            if it["sqlite_verdict"] == "syntax-error" and not r
        ]
        by_source = {}
        for src in ("compat", "regress"):
            idxs = [i for i, it in enumerate(items) if it["source"] == src]
            legal = [i for i in idxs if items[i]["sqlite_verdict"] != "syntax-error"]
            invalid = [i for i in idxs if items[i]["sqlite_verdict"] == "syntax-error"]
            by_source[src] = {
                "total": len(idxs),
                "sqlite_legal": len(legal),
                "sqlite_legal_accepted": sum(
                    1 for i in legal if not rejected[i]
                ),
                "sqlite_legal_rejected": sum(1 for i in legal if rejected[i]),
                "sqlite_syntax_error": len(invalid),
                "sqlite_syntax_error_rejected": sum(
                    1 for i in invalid if rejected[i]
                ),
                "sqlite_syntax_error_accepted": sum(
                    1 for i in invalid if not rejected[i]
                ),
            }
        out[backend] = {
            "total": len(items),
            "sqlite_legal_total": legal_total,
            "sqlite_legal_accepted": sum(
                1 for it, r in zip(items, rejected)
                if it["sqlite_verdict"] != "syntax-error" and not r
            ),
            "sqlite_legal_rejected": len(legal_rejected),
            "sqlite_legal_gap": len(legal_rejected),
            "sqlite_syntax_error_total": invalid_total,
            "sqlite_syntax_error_rejected": sum(
                1 for it, r in zip(items, rejected)
                if it["sqlite_verdict"] == "syntax-error" and r
            ),
            "sqlite_syntax_error_accepted": len(invalid_accepted),
            "by_source": by_source,
            "elapsed_seconds": round(elapsed, 2),
            "mismatch_details": {
                "sqlite_legal_rejected": [
                    {
                        "source": it["source"],
                        "file": it["file"],
                        "sql": it["sql"],
                    }
                    for it in legal_rejected[:100]
                ],
                "sqlite_syntax_error_accepted": [
                    {
                        "source": it["source"],
                        "file": it["file"],
                        "sql": it["sql"],
                    }
                    for it in invalid_accepted[:100]
                ],
            },
        }
    return out


def summarize_smoke(items, rejected_by_backend, elapsed):
    out = {}
    for backend, rejected in rejected_by_backend.items():
        rejections = [
            {"sql": it["sql"]}
            for it, r in zip(items, rejected)
            if r
        ]
        out[backend] = {
            "total": len(items),
            "accepted": sum(1 for r in rejected if not r),
            "rejected": sum(1 for r in rejected if r),
            "mismatches": len(rejections),
            "elapsed_seconds": round(elapsed, 2),
            "rejection_details": rejections[:100],
        }
    return out


def summarize_baseline(items, duck_rejected, duc_msgs, rejected_by_backend, elapsed):
    out = {}
    for backend, rejected in rejected_by_backend.items():
        mismatches = []
        for it, p, d, msg in zip(items, rejected, duck_rejected, duc_msgs):
            if p != d:
                mismatches.append(
                    {
                        "source": it.get("source", ""),
                        "file": it.get("file", ""),
                        "sql": it["sql"],
                        "dendro_rejected": p,
                        "duckdb_rejected": d,
                        "duckdb_message": msg,
                    }
                )
        out[backend] = {
            "total": len(items),
            "duckdb_parser_rejected": sum(1 for x in duck_rejected if x),
            "duckdb_accepted": sum(1 for x in duck_rejected if not x),
            "dendro_parse_errors": sum(1 for x in rejected if x),
            "dendro_accepted": sum(1 for x in rejected if not x),
            "mismatches": len(mismatches),
            "elapsed_seconds": round(elapsed, 2),
            "mismatch_details": mismatches[:100],
        }
    return out


def main():
    script_dir = Path(__file__).resolve().parent
    root = script_dir.parent

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus-dir", type=Path, default=default_corpus_dir())
    parser.add_argument(
        "--duckdb-bin",
        type=str,
        default=os.environ.get("DUCKDB_BIN", str(Path.home() / ".cache/duckdb-2.0.1/duckdb")),
    )
    parser.add_argument("--cpp-cli", type=Path, default=Path("build/peg-cli"))
    parser.add_argument("--rust-cli", type=Path, default=Path("build/peg-cli-rust"))
    parser.add_argument(
        "--smoke", type=Path, default=root / "tests" / "duckdb_feature_smoke.txt"
    )
    parser.add_argument("--jobs", type=int, default=12)
    parser.add_argument("--report-dir", type=Path, default=root / "reports")
    parser.add_argument("--skip-baseline", action="store_true")
    parser.add_argument("--skip-parity", action="store_true")
    parser.add_argument("--build-cpp", action="store_true")
    parser.add_argument("--build-rust", action="store_true")
    args = parser.parse_args()

    if args.build_cpp:
        subprocess.run(["bash", str(root / "scripts" / "build_cpp.sh")], check=True)
    if args.build_rust:
        subprocess.run(["bash", str(root / "scripts" / "build_rust.sh")], check=True)

    cpp_cli = args.cpp_cli if args.cpp_cli.is_absolute() else (Path.cwd() / args.cpp_cli).resolve()
    rust_cli = (
        args.rust_cli if args.rust_cli.is_absolute() else (Path.cwd() / args.rust_cli).resolve()
    )
    for cli in (cpp_cli, rust_cli):
        if not cli.exists():
            sys.exit(f"parser CLI not found: {cli}; run scripts/build_cpp.sh/scripts/build_rust.sh or pass --build-cpp/--build-rust")
    if not args.skip_baseline and not Path(args.duckdb_bin).exists():
        sys.exit(f"DuckDB CLI not found: {args.duckdb_bin}")

    corpus_dir = args.corpus_dir.resolve()
    corpus_items = load_sqlite_corpus(corpus_dir)
    smoke_items = load_smoke(args.smoke)
    sqlite_sqls = [it["sql"] for it in corpus_items]
    smoke_sqls = [it["sql"] for it in smoke_items]

    duckdb_version = ""
    if not args.skip_baseline:
        version_proc = subprocess.run(
            [args.duckdb_bin, "--version"], capture_output=True, text=True, timeout=30
        )
        duckdb_version = (version_proc.stdout or version_proc.stderr).strip()

    print(
        f"Verifying SQLite superset profile on {len(corpus_items)} corpus rows "
        f"({sum(1 for it in corpus_items if it['sqlite_verdict'] != 'syntax-error')} legal, "
        f"{sum(1 for it in corpus_items if it['sqlite_verdict'] == 'syntax-error')} syntax-error) "
        f"+ {len(smoke_items)} smoke rows...",
        file=sys.stderr,
    )

    # 1. SQLite corpus + smoke for both profiles.
    start = time.time()
    sqlite_rejected = {
        "cpp": run_cli(sqlite_sqls, cpp_cli, "sqlite"),
        "rust": run_cli(sqlite_sqls, rust_cli, "sqlite"),
    }
    sqlite_elapsed = time.time() - start
    start = time.time()
    smoke_rejected_sqlite = {
        "cpp": run_cli(smoke_sqls, cpp_cli, "sqlite"),
        "rust": run_cli(smoke_sqls, rust_cli, "sqlite"),
    }
    smoke_sqlite_elapsed = time.time() - start
    corpus_summary = summarize_sqlite(corpus_items, sqlite_rejected, sqlite_elapsed)
    smoke_sqlite_summary = summarize_smoke(
        smoke_items, smoke_rejected_sqlite, smoke_sqlite_elapsed
    )

    # 2. Cross-backend verbose parity (includes messages and syntax-error rows).
    parity = {"checked": 0, "mismatches": 0, "details": []}
    if not args.skip_parity:
        all_items = corpus_items + smoke_items
        all_sqls = [it["sql"] for it in all_items]
        cpp_verbose = run_cli(all_sqls, cpp_cli, "sqlite", verbose=True)
        rust_verbose = run_cli(all_sqls, rust_cli, "sqlite", verbose=True)
        for it, c, r in zip(all_items, cpp_verbose, rust_verbose):
            parity["checked"] += 1
            if c != r:
                parity["mismatches"] += 1
                if len(parity["details"]) < 50:
                    parity["details"].append(
                        {"sql": it["sql"], "cpp": c, "rust": r}
                    )

    # 3. DuckDB baseline (default per-profile generated parsers vs DuckDB CLI).
    baseline = {
        "corpus": {},
        "smoke": {},
        "duckdb_parser_rejected_total": 0,
        "duckdb_rejected_sqlite_legal_accepted": 0,
        "duckdb_rejected_sqlite_legal_rejected": 0,
        "duckdb_rejected_sqlite_syntax_error_rejected": 0,
        "duckdb_rejected_sqlite_syntax_error_accepted": 0,
        "duckdb_rejected_sqlite_legal_total": 0,
        "duckdb_parser_accepted_total": 0,
        "duckdb_accepted_accepted_by_sqlite": 0,
        "duckdb_accepted_rejected_by_sqlite": 0,
        "duckdb_legal_gap_after_sqlite_profile": 0,
    }
    if not args.skip_baseline:
        # Same 4628 fidelity set as verify_fidelity.py: compat (2234, incl 4
        # SQLite syntax-error rows classified by DuckDB) + regress legal (2394).
        fidelity_corpus_indices = [
            i
            for i, it in enumerate(corpus_items)
            if it["source"] == "compat" or it["sqlite_verdict"] != "syntax-error"
        ]
        fidelity_items = [corpus_items[i] for i in fidelity_corpus_indices]
        assert len(fidelity_items) == 4628, len(fidelity_items)
        print(
            f"Running DuckDB v2.0.1 CLI baseline on {len(fidelity_items)} corpus "
            f"+ {len(smoke_items)} smoke statements with {args.jobs} jobs...",
            file=sys.stderr,
        )
        baseline_items = fidelity_items + smoke_items
        base_sqls = [it["sql"] for it in baseline_items]
        start = time.time()
        duck_rejected, duck_msgs = run_duckdb_batch(base_sqls, args.duckdb_bin, args.jobs)
        # Default duckdb profile parsers.
        duckdb_profile_rejected = {
            "cpp": run_cli(base_sqls, cpp_cli, "duckdb"),
            "rust": run_cli(base_sqls, rust_cli, "duckdb"),
        }
        base_elapsed = time.time() - start
        base_summary = summarize_baseline(
            baseline_items,
            duck_rejected,
            duck_msgs,
            duckdb_profile_rejected,
            base_elapsed,
        )
        baseline["corpus"] = {
            backend: summarize_baseline(
                fidelity_items,
                duck_rejected[: len(fidelity_items)],
                duck_msgs[: len(fidelity_items)],
                {
                    backend: duckdb_profile_rejected[backend][: len(fidelity_items)]
                },
                base_elapsed,
            )[backend]
            for backend in ("cpp", "rust")
        }
        baseline["smoke"] = {
            backend: summarize_baseline(
                smoke_items,
                duck_rejected[len(fidelity_items) :],
                duck_msgs[len(fidelity_items) :],
                {
                    backend: duckdb_profile_rejected[backend][len(fidelity_items) :]
                },
                base_elapsed,
            )[backend]
            for backend in ("cpp", "rust")
        }
        baseline["duckdb_parser_rejected_total"] = sum(
            1 for x in duck_rejected[: len(fidelity_items)] if x
        )
        # Baseline gap accounting against SQLite verdicts and sqlite profile.
        legal_idx = [
            i
            for i, it in enumerate(fidelity_items)
            if it["sqlite_verdict"] != "syntax-error"
        ]
        invalid_idx = [
            i
            for i, it in enumerate(fidelity_items)
            if it["sqlite_verdict"] == "syntax-error"
        ]
        for i in range(len(fidelity_items)):
            it = fidelity_items[i]
            corpus_i = fidelity_corpus_indices[i]
            accepted_by_sqlite = (
                not sqlite_rejected["cpp"][corpus_i]
                and not sqlite_rejected["rust"][corpus_i]
            )
            if not duck_rejected[i]:
                baseline["duckdb_parser_accepted_total"] += 1
                if accepted_by_sqlite:
                    baseline["duckdb_accepted_accepted_by_sqlite"] += 1
                else:
                    baseline["duckdb_accepted_rejected_by_sqlite"] += 1
                continue
            if it["sqlite_verdict"] == "syntax-error":
                if not accepted_by_sqlite:
                    baseline["duckdb_rejected_sqlite_syntax_error_rejected"] += 1
                else:
                    baseline["duckdb_rejected_sqlite_syntax_error_accepted"] += 1
            else:
                baseline["duckdb_rejected_sqlite_legal_total"] += 1
                if accepted_by_sqlite:
                    baseline["duckdb_rejected_sqlite_legal_accepted"] += 1
                else:
                    baseline["duckdb_rejected_sqlite_legal_rejected"] += 1
        baseline["duckdb_legal_gap_after_sqlite_profile"] = baseline[
            "duckdb_rejected_sqlite_legal_rejected"
        ]
        baseline["duckdb"] = {"cli": args.duckdb_bin, "version": duckdb_version}
        baseline["fidelity_corpus_total"] = len(fidelity_items)
        baseline["fidelity_smoke_total"] = len(smoke_items)

    exit_failed = False
    summary = {
        "generated_by": "scripts/verify_sqlite_superset.py",
        "criterion": (
            "SQLite 3.50.4 oracle: syntax-error verdict must be REJECTed; all "
            "other verdicts (ok/exec-error) are SQLite-legal and must be ACCEPTed. "
            "DuckDB baseline: unmodified DuckDB v2.0.1 CLI 'Parser Error:' "
            "classification must match the default duckdb profile with 0 mismatches."
        ),
        "sqlite": {
            "cli": args.duckdb_bin,
            "version": duckdb_version,
        },
        "corpus": {
            "dir": str(corpus_dir),
        },
        "smoke": {
            "file": str(args.smoke),
            "total": len(smoke_items),
        },
        "backends": {
            "cpp": {
                "cli": str(cpp_cli),
                "profile": "sqlite",
                "corpus": corpus_summary["cpp"],
                "smoke": smoke_sqlite_summary["cpp"],
            },
            "rust": {
                "cli": str(rust_cli),
                "profile": "sqlite",
                "corpus": corpus_summary["rust"],
                "smoke": smoke_sqlite_summary["rust"],
            },
        },
        "cross_backend_parity": parity,
        "duckdb_baseline": baseline,
    }
    # Explicit target assertions (documented in report).
    summary["targets"] = {
        "sqlite_legal_total": 4624,
        "sqlite_legal_accepted_required": 4624,
        "sqlite_legal_gap_required": 0,
        "sqlite_syntax_error_total": 7,
        "sqlite_syntax_error_rejected_required": 7,
        "duckdb_smoke_accepted_required": 156,
        "duckdb_baseline_mismatches_required": 0,
        "duckdb_rejected_rows_before": 789,
        "duckdb_parser_accepted_rows_before": 3839,
        "duckdb_rejected_sqlite_legal_total": 785,
        "duckdb_rejected_sqlite_legal_gap_after": 0,
    }
    summary["result"] = {
        "sqlite_legal_accepted": {
            b: summary["backends"][b]["corpus"]["sqlite_legal_accepted"]
            for b in ("cpp", "rust")
        },
        "sqlite_legal_gap": {
            b: summary["backends"][b]["corpus"]["sqlite_legal_gap"]
            for b in ("cpp", "rust")
        },
        "sqlite_syntax_error_rejected": {
            b: summary["backends"][b]["corpus"]["sqlite_syntax_error_rejected"]
            for b in ("cpp", "rust")
        },
        "duckdb_smoke_accepted": {
            b: summary["backends"][b]["smoke"]["accepted"] for b in ("cpp", "rust")
        },
        "duckdb_baseline_mismatches": (
            {
                b: baseline["corpus"][b]["mismatches"]
                + baseline["smoke"][b]["mismatches"]
                for b in ("cpp", "rust")
            }
            if baseline["corpus"]
            else None
        ),
        "cross_backend_verbose_mismatches": parity["mismatches"],
    }

    args.report_dir.mkdir(parents=True, exist_ok=True)

    def write_json(name, data):
        path = args.report_dir / name
        path.write_text(
            json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        print(f"Wrote {path}", file=sys.stderr)

    for backend in ("cpp", "rust"):
        single = {
            "generated_by": "scripts/verify_sqlite_superset.py",
            "backend": backend,
            "profile": "sqlite",
            "criterion": summary["criterion"],
            "sqlite": summary["sqlite"],
            "dendro_peg": {
                "cli": summary["backends"][backend]["cli"],
                "grammar": (
                    "DuckDB v2.0.1 vendor grammar + grammar/cli-shell + "
                    "grammar/overlays/sqlite-*.overlay (sqlite profile); "
                    "profileized lexer/parser-stage policies"
                ),
            },
            "corpus": {
                "dir": str(corpus_dir),
                **summary["backends"][backend]["corpus"],
            },
            "smoke": {
                "file": str(args.smoke),
                **summary["backends"][backend]["smoke"],
            },
            "duckdb_baseline": (
                {
                    "corpus": baseline["corpus"][backend],
                    "smoke": baseline["smoke"][backend],
                }
                if baseline["corpus"]
                else {}
            ),
            "cross_backend_parity": parity,
            "targets": summary["targets"],
        }
        write_json(f"sqlite_superset_{backend}.json", single)
    write_json("sqlite_superset_4628.json", summary)

    for backend in ("cpp", "rust"):
        c = summary["backends"][backend]["corpus"]
        s = summary["backends"][backend]["smoke"]
        print(
            f"{backend} sqlite: corpus total={c['total']} legal_accepted={c['sqlite_legal_accepted']}/"
            f"{c['sqlite_legal_total']} legal_gap={c['sqlite_legal_gap']} "
            f"syntax_error_rejected={c['sqlite_syntax_error_rejected']}/"
            f"{c['sqlite_syntax_error_total']} smoke_accepted={s['accepted']}/{s['total']}",
            file=sys.stderr,
        )
        if (
            c["sqlite_legal_accepted"] != 4624
            or c["sqlite_legal_rejected"] != 0
            or c["sqlite_syntax_error_rejected"] != 7
            or s["accepted"] != 156
        ):
            exit_failed = True
        if baseline["corpus"]:
            bm = baseline["corpus"][backend]["mismatches"] + baseline["smoke"][backend]["mismatches"]
            print(
                f"{backend} duckdb baseline: corpus_mismatches={baseline['corpus'][backend]['mismatches']} "
                f"smoke_mismatches={baseline['smoke'][backend]['mismatches']}",
                file=sys.stderr,
            )
            if bm != 0:
                exit_failed = True
    if parity["mismatches"] != 0:
        exit_failed = True
    if baseline["corpus"]:
        if (
            baseline["duckdb_parser_rejected_total"] != 789
            or baseline["duckdb_parser_accepted_total"] != 3839
            or baseline["duckdb_accepted_rejected_by_sqlite"] != 0
            or baseline["duckdb_rejected_sqlite_legal_rejected"] != 0
            or baseline["duckdb_rejected_sqlite_legal_accepted"] != 785
            or baseline["duckdb_rejected_sqlite_syntax_error_rejected"] != 4
        ):
            exit_failed = True
    if exit_failed:
        sys.exit(1)


if __name__ == "__main__":
    main()

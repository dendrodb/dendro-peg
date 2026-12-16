#!/usr/bin/env python3
"""Verify the generated dendro-peg C++ parser 1:1 against the unmodified
DuckDB v2.0.1 CLI on the full 4628-statement SQLite corpus and the DuckDB
feature smoke corpus.

The generated parser is run in process batch mode (peg-cli --stdin) and the
oracle is the unmodified DuckDB CLI (-c SQL); classification matches
scripts/duckdb_sqlite_diff.py: any stderr containing 'Parser Error:' is a
parser rejection, everything else means the parser accepted the syntax.

Usage:
  python3 -I scripts/verify_fidelity.py \
      [--corpus-dir DIR] [--duckdb-bin PATH] [--peg-cli build/peg-cli] \
      [--smoke tests/duckdb_feature_smoke.txt] [--jobs 8] \
      [--report-out reports/fidelity_4628.json]

Build the parser first with scripts/build_cpp.sh (or pass --build).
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
    here = Path(__file__).resolve().parent.parent
    return here.parent / "dendro-parse" / "tests" / "corpus"


def load_corpus(corpus_dir: Path):
    items = []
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
        items.append({"source": "compat", "file": file_name, "sql": sql})
    regress_path = corpus_dir / "sqlite_regress_sample.json"
    data = json.loads(regress_path.read_text(encoding="utf-8"))
    for st in data.get("statements", []):
        if st.get("verdict") == "syntax-error":
            continue
        items.append(
            {
                "source": "regress",
                "file": st.get("file", ""),
                "sql": st["sql"],
            }
        )
    return items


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
    with tempfile.TemporaryDirectory(prefix="dendro-peg-fidelity-") as tmpdir:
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


def run_peg_cli(sqls, peg_cli):
    if not sqls:
        return []
    for sql in sqls:
        if "\n" in sql or "\r" in sql:
            raise SystemExit("line-oriented corpus contains embedded newline")
    inp = "\n".join(sqls) + "\n"
    proc = subprocess.run(
        [peg_cli, "--stdin"],
        input=inp,
        capture_output=True,
        text=True,
        timeout=120,
    )
    if proc.returncode != 0:
        raise SystemExit(
            f"peg-cli --stdin failed with {proc.returncode}: {proc.stderr[:500]}"
        )
    lines = proc.stdout.splitlines()
    if len(lines) != len(sqls):
        raise SystemExit(
            f"peg-cli output line count {len(lines)} != input count {len(sqls)}"
        )
    return [line.strip() != "ACCEPT" for line in lines]


def verify_set(items, peg_cli, duckdb_bin, jobs, label):
    sqls = [it["sql"] for it in items]
    start = time.time()
    peg_rejected = run_peg_cli(sqls, peg_cli)
    duck_rejected, duck_msgs = run_duckdb_batch(sqls, duckdb_bin, jobs)
    elapsed = time.time() - start
    mismatches = []
    for item, p, d, msg in zip(items, peg_rejected, duck_rejected, duck_msgs):
        if p != d:
            mismatches.append(
                {
                    "source": item.get("source", label),
                    "file": item.get("file", ""),
                    "sql": item["sql"],
                    "dendro_peg_rejected": p,
                    "duckdb_rejected": d,
                    "duckdb_message": msg,
                }
            )
    by_source = {}
    for src in sorted({it.get("source", "") for it in items}):
        idxs = [i for i, it in enumerate(items) if it.get("source", "") == src]
        by_source[src] = {
            "total": len(idxs),
            "duckdb_parser_rejected": sum(1 for i in idxs if duck_rejected[i]),
            "dendro_peg_parse_errors": sum(1 for i in idxs if peg_rejected[i]),
            "mismatches": sum(1 for i in idxs if peg_rejected[i] != duck_rejected[i]),
        }
    summary = {
        "label": label,
        "total": len(items),
        "duckdb_parser_rejected": sum(1 for x in duck_rejected if x),
        "duckdb_accepted": sum(1 for x in duck_rejected if not x),
        "dendro_peg_parse_errors": sum(1 for x in peg_rejected if x),
        "dendro_peg_accepted": sum(1 for x in peg_rejected if not x),
        "mismatches": len(mismatches),
        "elapsed_seconds": round(elapsed, 2),
        "by_source": by_source,
        "mismatch_details": mismatches[:100],
    }
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus-dir", type=Path, default=default_corpus_dir())
    parser.add_argument(
        "--duckdb-bin",
        type=str,
        default=os.environ.get("DUCKDB_BIN", str(Path.home() / ".cache/duckdb-2.0.1/duckdb")),
    )
    parser.add_argument("--peg-cli", type=Path, default=Path("build/peg-cli"))
    parser.add_argument(
        "--smoke",
        type=Path,
        default=Path(__file__).resolve().parent.parent / "tests" / "duckdb_feature_smoke.txt",
    )
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument(
        "--report-out",
        type=Path,
        default=Path("reports/fidelity_4628.json"),
    )
    parser.add_argument("--build", action="store_true", help="run scripts/build_cpp.sh first")
    args = parser.parse_args()

    root = Path(__file__).resolve().parent.parent
    if args.build:
        subprocess.run(["bash", str(root / "scripts" / "build_cpp.sh")], check=True)
    peg_cli = args.peg_cli
    if not peg_cli.is_absolute():
        peg_cli = (Path.cwd() / peg_cli).resolve()
    if not peg_cli.exists():
        sys.exit(f"parser CLI not found: {peg_cli}; run scripts/build_cpp.sh or pass --build")
    if not Path(args.duckdb_bin).exists():
        sys.exit(f"DuckDB CLI not found: {args.duckdb_bin}")

    corpus_dir = args.corpus_dir.resolve()
    items = load_corpus(corpus_dir)
    version_proc = subprocess.run(
        [args.duckdb_bin, "--version"], capture_output=True, text=True, timeout=30
    )
    duckdb_version = (version_proc.stdout or version_proc.stderr).strip()
    print(f"Verifying {len(items)} corpus statements against DuckDB {duckdb_version}...", file=sys.stderr)
    corpus_summary = verify_set(items, str(peg_cli), args.duckdb_bin, args.jobs, "corpus")

    smoke_items = []
    if args.smoke.exists():
        for line in args.smoke.read_text(encoding="utf-8").splitlines():
            line = line.rstrip()
            if not line or line.lstrip().startswith("#"):
                continue
            smoke_items.append({"source": "smoke", "file": args.smoke.name, "sql": line})
    print(f"Verifying {len(smoke_items)} feature smoke statements...", file=sys.stderr)
    smoke_summary = verify_set(smoke_items, str(peg_cli), args.duckdb_bin, args.jobs, "smoke")

    report = {
        "generated_by": "scripts/verify_fidelity.py",
        "criterion": (
            "accept/reject 1:1: DuckDB rejection = stderr contains 'Parser Error:' "
            "(unmodified DuckDB v2.0.1 CLI with default ShellGrammarExtension); "
            "dendro-peg rejection = generated C++ parser outputs PARSE_ERROR"
        ),
        "duckdb": {"cli": args.duckdb_bin, "version": duckdb_version},
        "dendro_peg": {
            "cli": str(peg_cli),
            "grammar": (
                "DuckDB v2.0.1 vendor grammar + grammar/cli-shell overlay "
                "(ShellGrammarExtension; CLI parity) + empty grammar/overlays"
            ),
        },
        "corpus": {
            "dir": str(corpus_dir),
            **{k: v for k, v in corpus_summary.items() if k != "mismatch_details"},
        },
        "corpus_mismatch_details": corpus_summary["mismatch_details"],
        "smoke": {
            "file": str(args.smoke),
            **{k: v for k, v in smoke_summary.items() if k != "mismatch_details"},
        },
        "smoke_mismatch_details": smoke_summary["mismatch_details"],
        "total_mismatches": corpus_summary["mismatches"] + smoke_summary["mismatches"],
    }
    args.report_out.parent.mkdir(parents=True, exist_ok=True)
    args.report_out.write_text(
        json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    print(f"Wrote {args.report_out}", file=sys.stderr)
    print(
        f"corpus: total={corpus_summary['total']} "
        f"duckdb_rejected={corpus_summary['duckdb_parser_rejected']} "
        f"dendro_rejected={corpus_summary['dendro_peg_parse_errors']} "
        f"mismatches={corpus_summary['mismatches']}; "
        f"smoke: total={smoke_summary['total']} mismatches={smoke_summary['mismatches']}",
        file=sys.stderr,
    )
    if report["total_mismatches"] != 0:
        sys.exit(1)


if __name__ == "__main__":
    main()

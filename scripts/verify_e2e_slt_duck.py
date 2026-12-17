#!/usr/bin/env python3
"""Verify the SLT(Duck) baseline + Phase-1 e2e reconstructibility boundary.

This is a cross-repository reporting gate:
  * dendro-peg parser baselines must stay at the committed zero-regression
    targets (DuckDB fidelity 0 mismatches; SQLite superset 4624/4624 + 7/7 +
    156/156 + cross-backend 0 mismatches).
  * dendro-parse direct e2e corpus reports for SLT(Duck) fixtures must
    classify every parser-accepted row in byte2byte mode with silent_loss == 0
    and explicit_unsupported == 0 (the parser-rejected rows are explicit
    parse_error).

Usage:
  python3 -I scripts/verify_e2e_slt_duck.py [--e2e-reports DIR] [--out FILE]

Default e2e reports dir: sibling `dendro-parse/reports/e2e` (or
`dendro-db/dendro-parse/reports/e2e` when nested).  Writes
`reports/e2e_slt_duck.json` and exits nonzero on any regression.
"""

import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def default_e2e_reports() -> Path:
    candidates = [
        ROOT.parent / "dendro-parse" / "reports" / "e2e",
        ROOT.parent / "dendro-db" / "dendro-parse" / "reports" / "e2e",
    ]
    for candidate in candidates:
        if (candidate / "slt_oracle.json").exists():
            return candidate
    return candidates[0]


def fail(message: str) -> None:
    print(f"ERROR: {message}", file=sys.stderr)
    raise SystemExit(1)


def load_json(path: Path):
    if not path.exists():
        fail(f"missing report: {path}")
    return json.loads(path.read_text(encoding="utf-8"))


def check_parser_baselines(reports: Path) -> dict:
    fidelity = load_json(reports / "fidelity_4628.json")
    superset = load_json(reports / "sqlite_superset_4628.json")
    if fidelity.get("total_mismatches") != 0:
        fail("duckdb baseline fidelity mismatches != 0")
    corpus = fidelity.get("corpus", {})
    smoke = fidelity.get("smoke", {})
    if corpus.get("total") != 4628 or corpus.get("duckdb_accepted") != 3839:
        fail(f"duckdb fidelity corpus drift: {corpus}")
    if corpus.get("dendro_peg_parse_errors") != 789 or corpus.get("mismatches") != 0:
        fail(f"duckdb fidelity corpus mismatch: {corpus}")
    if smoke.get("total") != 156 or smoke.get("dendro_peg_accepted") != 156:
        fail(f"duckdb fidelity smoke drift: {smoke}")
    if smoke.get("mismatches") != 0:
        fail(f"duckdb fidelity smoke mismatch: {smoke}")

    result = superset.get("result", {})
    expected = {
        "sqlite_legal_accepted": {"cpp": 4624, "rust": 4624},
        "sqlite_legal_gap": {"cpp": 0, "rust": 0},
        "sqlite_syntax_error_rejected": {"cpp": 7, "rust": 7},
        "duckdb_smoke_accepted": {"cpp": 156, "rust": 156},
        "duckdb_baseline_mismatches": {"cpp": 0, "rust": 0},
        "cross_backend_verbose_mismatches": 0,
    }
    if result != expected:
        fail(f"sqlite superset baseline drift: {result} != {expected}")
    targets = superset.get("targets", {})
    if targets.get("sqlite_legal_total") != 4624 or targets.get("sqlite_syntax_error_total") != 7:
        fail(f"sqlite superset target drift: {targets}")
    cross = superset.get("cross_backend_parity", {})
    if cross.get("mismatches") != 0:
        fail(f"cross-backend parity drift: {cross}")

    return {
        "duckdb_profile_fidelity": {
            "corpus_total": 4628,
            "accepted": corpus.get("duckdb_accepted"),
            "rejected": corpus.get("duckdb_parser_rejected"),
            "mismatches": corpus.get("mismatches"),
            "smoke_total": 156,
            "smoke_accepted": smoke.get("dendro_peg_accepted"),
            "smoke_mismatches": smoke.get("mismatches"),
            "total_mismatches": fidelity.get("total_mismatches"),
        },
        "sqlite_superset_profile": {
            "sqlite_legal_total": targets.get("sqlite_legal_total"),
            "sqlite_legal_accepted_cpp": result.get("sqlite_legal_accepted", {}).get("cpp"),
            "sqlite_legal_accepted_rust": result.get("sqlite_legal_accepted", {}).get("rust"),
            "sqlite_legal_gap_cpp": result.get("sqlite_legal_gap", {}).get("cpp"),
            "sqlite_legal_gap_rust": result.get("sqlite_legal_gap", {}).get("rust"),
            "sqlite_syntax_error_rejected_cpp": result.get("sqlite_syntax_error_rejected", {}).get("cpp"),
            "sqlite_syntax_error_rejected_rust": result.get("sqlite_syntax_error_rejected", {}).get("rust"),
            "duckdb_smoke_accepted_cpp": result.get("duckdb_smoke_accepted", {}).get("cpp"),
            "duckdb_smoke_accepted_rust": result.get("duckdb_smoke_accepted", {}).get("rust"),
            "duckdb_baseline_mismatches": result.get("duckdb_baseline_mismatches"),
            "cross_backend_checked": cross.get("checked"),
            "cross_backend_mismatches": cross.get("mismatches"),
        },
    }


def check_oracle_reports(gate_dir: Path) -> dict:
    oracle_dir = gate_dir.parent / "oracle"
    out = {}
    for dialect in ("duckdb", "sqlite"):
        report = load_json(oracle_dir / f"{dialect}_semantics.json")
        total = report.get("total")
        passed = report.get("passed")
        failed = report.get("failed")
        if None in (total, passed, failed):
            fail(f"oracle report {dialect}: missing counts")
        if failed != 0 or passed != total or total == 0:
            fail(f"oracle report {dialect}: passed={passed}/{total} failed={failed}")
        out[dialect] = {
            "total": total,
            "passed": passed,
            "failed": failed,
            "oracle_binary": report.get("oracle_binary", ""),
        }
    return out


def check_e2e_reports(gate_dir: Path) -> dict:
    names = [
        "slt_oracle",
        "slt_duck_duckdb_smoke",
        "slt_duck_sqlite_superset_smoke",
    ]
    summaries = {}
    for name in names:
        report = load_json(gate_dir / f"{name}.json")
        total = report.get("total")
        supported = report.get("supported")
        emitted = report.get("emitted")
        unsupported = report.get("explicit_unsupported")
        parse_error = report.get("parse_error")
        silent_loss = report.get("silent_loss")
        if None in (total, supported, emitted, unsupported, parse_error, silent_loss):
            fail(f"{name}: missing required count field(s): {sorted(report)}")
        if silent_loss != 0:
            fail(f"{name}: silent_loss={silent_loss} (must be 0)")
        if unsupported != 0:
            fail(f"{name}: explicit_unsupported={unsupported} (byte2byte expects 0)")
        if report.get("strategy") != "byte2byte":
            fail(f"{name}: expected byte2byte strategy, got {report.get('strategy')!r}")
        if total != supported + parse_error:
            fail(f"{name}: row classification does not add up: {report}")
        if emitted != supported:
            fail(f"{name}: emitted={emitted} != supported={supported}")
        summaries[name] = {
            "total": total,
            "supported": supported,
            "emitted": emitted,
            "explicit_unsupported": unsupported,
            "parse_error": parse_error,
            "silent_loss": silent_loss,
        }
    return summaries


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--e2e-reports", type=Path, default=default_e2e_reports())
    parser.add_argument("--out", type=Path, default=ROOT / "reports" / "e2e_slt_duck.json")
    args = parser.parse_args()

    reports_dir = ROOT / "reports"
    baselines = check_parser_baselines(reports_dir)
    e2e = check_e2e_reports(args.e2e_reports)
    oracle = check_oracle_reports(args.e2e_reports)
    out = {
        "generated_by": "scripts/verify_e2e_slt_duck.py",
        "criterion": (
            "dendro-peg parser baselines stay at zero regression; SLT(Duck) e2e "
            "corpus rows are classified by the dendro-parse direct byte2byte gate "
            "with silent_loss == 0 and explicit_unsupported == 0 (parser-rejected "
            "rows are explicit parse_error)."
        ),
        "parser_baselines": baselines,
        "e2e_gate_reports": e2e,
        "semantic_oracle_reports": oracle,
        "bridge": {
            "parser_profiles": ["duckdb", "sqlite (superset)"],
            "recognition_source": "dendro-peg generated C++/Rust parsers",
            "parse_tree_api": "parse_sql_tree / parse_sql_tree_bytes(sql, DialectProfile::DuckDb|Sqlite)",
            "ir_emit_pipeline": "dendro-parse parse-tree bridge -> dendro-ir (std.* + duckdb.* + encoding_style) -> dendro-parse emit_ir",
            "slt_duck_mode": (
                "SQLite-compatible syntax keeps semantic std.* lowering; DuckDB syntax lowers the generated "
                "PEG parse tree into duckdb.rule/token/trivia/option IR; byte2byte preserves exact source bytes "
                "via std.encoding_style chunks; parser-boundary rows stay explicit parse_error, never silent loss"
            ),
            "all_silent_loss_zero": all(r["silent_loss"] == 0 for r in e2e.values()),
            "all_oracle_cases_pass": all(r["failed"] == 0 for r in oracle.values()),
        },
    }
    args.out.write_text(json.dumps(out, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(
        "ok: duckdb fidelity 0 mismatches; sqlite superset 4624/4624 + 7/7 + 156/156; "
        f"SLT(Duck) e2e silent_loss=0 ({len(e2e)} reports) -> {args.out}"
    )


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Analyze collected SP-16 bare-metal HIL telemetry and emit a graded row."""
from __future__ import annotations

import argparse
import json
import math
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path

BUDGET_US = 1451.25
RSS_LIMIT_MIB = 832
TEMP_WARN_C = 65.0
TEMP_FAIL_C = 75.0

REQUIRED_EVIDENCE_FILES = (
    "evidence.jsonl",
    "sp16-app-status.json",
    "dmesg.txt",
    "pstore.txt",
)
IGNORED_FILES = {
    "telemetry-summary.json",
    "telemetry-results.md",
    "collection-failures.jsonl",
    "hil-result.json",
    "suite-rc.json",
    "tracing-status.json",
    "rtla-path.txt",
}

SP16LIVE_SHA = None
NEWKERNEL_SHA = None


def _reject_json_constant(token):
    raise ValueError(f"non-finite JSON constant rejected: {token}")


def _json_loads(text):
    return json.loads(text, parse_constant=_reject_json_constant)


def _repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def _git_sha(repo_path: Path | None = None) -> str:
    env = os.environ.get("SP16LIVE_SHA") or os.environ.get("SP16_SHA")
    if env:
        return env
    candidates = []
    if repo_path is not None:
        candidates.append(repo_path)
    candidates.append(_repo_root())
    for c in candidates:
        try:
            out = subprocess.check_output(
                ["git", "-C", str(c), "rev-parse", "HEAD"],
                stderr=subprocess.DEVNULL,
                text=True,
            ).strip()
            if out:
                return out
        except (OSError, subprocess.CalledProcessError):
            continue
    return "unknown-sp16live-sha"


def _newkernel_sha() -> str:
    env = os.environ.get("NEWKERNEL_SHA") or os.environ.get("NEWKERNEL_GIT_SHA")
    if env:
        return env
    return "unknown-newkernel-sha"


def percentile(sorted_vals, frac):
    # frac in (0,1]; nearest-rank ceil(frac*n), matching repo convention.
    n = len(sorted_vals)
    if n == 0:
        return 0
    rank = math.ceil(frac * n)
    if rank < 1:
        rank = 1
    if rank > n:
        rank = n
    return sorted_vals[rank - 1]


def compute_percentiles(values):
    s = sorted(values)
    n = len(s)
    if n == 0:
        return {"p50": 0, "p95": 0, "p99": 0, "p99_9": 0, "max": 0, "count": 0}
    return {
        "p50": percentile(s, 0.50),
        "p95": percentile(s, 0.95),
        "p99": percentile(s, 0.99),
        "p99_9": percentile(s, 0.999),
        "max": s[-1],
        "count": n,
    }


def pct_of_budget(value):
    try:
        num = float(value)
    except (TypeError, ValueError, OverflowError, ZeroDivisionError):
        return 0.0
    if not math.isfinite(num):
        return 0.0
    return round((num / BUDGET_US) * 100.0, 2)


def _number(value):
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value if value.bit_length() <= 1024 else None
    if isinstance(value, float):
        return value if math.isfinite(value) else None
    if isinstance(value, str):
        try:
            num = float(value.strip())
        except ValueError:
            return None
        return num if math.isfinite(num) else None
    return None


class Collector:
    def __init__(self):
        self.latencies = []
        self.rt_p99_us = 0.0
        self.rt_max_us = 0.0
        self.xruns = 0
        self.ssi_fifo_errors = 0
        self.cyclic_errors = 0
        self.rt_allocs = 0
        self.peak_rss_mib = 0
        self.peak_soc_temp_c = 0.0
        self.on_count = 0
        self.off_count = 0
        self.pdn_timeouts = 0
        self.evidence_phases = []
        self.evidence_fail_phases = []
        self.evidence_grade = None
        self.evidence_total_fail = 0
        self.midi_status = None
        self.midi_jitter_p99_us = None
        self.collection_failures = []
        self.missing_required = []
        self.pstore_non_empty = False
        self.evidence_parse_errors = 0
        self.evidence_present = False

    def add_latency(self, v):
        num = _number(v)
        if num is not None:
            self.latencies.append(num)

    def merge_scalar(self, key, value):
        kl = key.lower()
        num = _number(value)
        if num is None:
            return
        iv = int(num)
        if kl in ("xruns", "xrun_count"):
            self.xruns = max(self.xruns, iv)
        elif kl in ("ssi_fifo_errors", "ssi_faults", "fifo_errors"):
            self.ssi_fifo_errors = max(self.ssi_fifo_errors, iv)
        elif kl == "cyclic_errors":
            self.cyclic_errors = max(self.cyclic_errors, iv)
        elif kl in ("rt_allocs", "rt_alloc_count", "rt_allocations", "rt_alloc"):
            self.rt_allocs = max(self.rt_allocs, iv)
        elif kl in ("rss_mib", "ram_used_mib", "peak_rss_mib"):
            self.peak_rss_mib = max(self.peak_rss_mib, iv)
        elif kl == "temp_mc":
            self.peak_soc_temp_c = max(self.peak_soc_temp_c, num / 1000.0)
        elif kl in ("soc_temp_c", "temp_c"):
            self.peak_soc_temp_c = max(self.peak_soc_temp_c, num)
        elif kl == "rt_p99_us":
            self.rt_p99_us = max(self.rt_p99_us, num)
        elif kl == "rt_max_us":
            self.rt_max_us = max(self.rt_max_us, num)
        elif kl == "on_count":
            self.on_count = max(self.on_count, iv)
        elif kl == "off_count":
            self.off_count = max(self.off_count, iv)
        elif kl == "pdn_timeouts":
            self.pdn_timeouts = max(self.pdn_timeouts, iv)
        elif kl == "p99_us":
            self.midi_jitter_p99_us = max(self.midi_jitter_p99_us or 0.0, num)

    def walk(self, obj):
        if isinstance(obj, dict):
            for k, v in obj.items():
                kl = str(k).lower()
                if kl in ("rt_latency_us", "latencies") and isinstance(v, list):
                    for item in v:
                        if isinstance(item, dict):
                            for lk, lv in item.items():
                                if str(lk).lower() in ("us", "latency_us", "value"):
                                    self.add_latency(lv)
                        else:
                            self.add_latency(item)
                elif kl not in ("rt_latency_us", "latencies"):
                    self.merge_scalar(kl, v)
                if isinstance(v, (dict, list)):
                    self.walk(v)
        elif isinstance(obj, list):
            for item in obj:
                self.walk(item)

    def parse_evidence_jsonl(self, text):
        for line in text.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                obj = _json_loads(line)
            except (json.JSONDecodeError, ValueError):
                self.evidence_parse_errors += 1
                continue
            if not isinstance(obj, dict):
                self.evidence_parse_errors += 1
                continue
            if obj.get("summary") is True:
                grade = obj.get("grade")
                if isinstance(grade, str):
                    self.evidence_grade = grade.strip().upper()
                total_fail = _number(obj.get("total_fail"))
                if total_fail is not None:
                    self.evidence_total_fail = max(self.evidence_total_fail, int(total_fail))
                self.walk(obj)
                continue
            phase = obj.get("phase")
            status = obj.get("status")
            grade = obj.get("grade")
            total_fail = _number(obj.get("total_fail"))
            self.evidence_phases.append(
                {"phase": phase, "status": status, "grade": grade, "total_fail": total_fail}
            )
            phase_fail = False
            if isinstance(status, str) and status.strip().upper() in ("FAIL", "ERROR"):
                phase_fail = True
            if isinstance(grade, str) and grade.strip().upper() in ("S", "FAIL"):
                phase_fail = True
            if total_fail is not None and total_fail > 0:
                phase_fail = True
            if phase_fail:
                self.evidence_fail_phases.append(str(phase or "unknown"))
            self.walk(obj)

    def parse_pioneer_text(self, text):
        for line in text.splitlines():
            key, sep, val = line.partition(":")
            if not sep:
                continue
            key = key.strip().lower()
            num_text = ""
            for ch in val.strip():
                if ch.isdigit() or ch == ".":
                    num_text += ch
                elif num_text:
                    break
            if not num_text:
                continue
            try:
                num = float(num_text)
            except ValueError:
                continue
            self.merge_scalar(key, num)


def collect_from_dir(root: Path) -> Collector:
    c = Collector()
    try:
        root_exists = root.exists()
        root_is_dir = root.is_dir()
    except OSError as exc:
        c.collection_failures.append({"reason": "root_unreadable", "error": type(exc).__name__})
        for name in REQUIRED_EVIDENCE_FILES:
            c.missing_required.append(name)
        return c
    if not root_exists:
        for name in REQUIRED_EVIDENCE_FILES:
            c.missing_required.append(name)
        return c
    if not root_is_dir:
        c.collection_failures.append({"reason": "root_not_directory"})
        for name in REQUIRED_EVIDENCE_FILES:
            c.missing_required.append(name)
        return c

    try:
        present = {p.name.lower() for p in root.iterdir() if p.is_file()}
    except OSError as exc:
        c.collection_failures.append({"reason": "root_unreadable", "error": type(exc).__name__})
        for name in REQUIRED_EVIDENCE_FILES:
            c.missing_required.append(name)
        return c
    for name in REQUIRED_EVIDENCE_FILES:
        if name not in present:
            c.missing_required.append(name)

    failures_path = root / "collection-failures.jsonl"
    if failures_path.is_file():
        try:
            failures_text = failures_path.read_text(encoding="utf-8", errors="replace")
        except OSError as exc:
            c.collection_failures.append(
                {"reason": "collection_failures_unreadable", "error": type(exc).__name__}
            )
            failures_text = ""
        for line in failures_text.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                c.collection_failures.append(_json_loads(line))
            except (json.JSONDecodeError, ValueError):
                c.collection_failures.append({"reason": "malformed_collection_failure"})

    tracing_path = root / "tracing-status.json"
    if tracing_path.is_file():
        try:
            tracing = _json_loads(tracing_path.read_text(encoding="utf-8", errors="replace"))
            if isinstance(tracing, dict) and tracing.get("status") == "rtla_unavailable":
                c.collection_failures.append({"artifact": "rtla", "reason": "rtla_unavailable"})
        except (json.JSONDecodeError, ValueError, OSError):
            pass

    try:
        discovered_paths = sorted(root.rglob("*"))
    except OSError as exc:
        c.collection_failures.append({"reason": "root_unreadable", "error": type(exc).__name__})
        return c

    for path in discovered_paths:
        if not path.is_file():
            continue
        name = path.name.lower()
        if name in IGNORED_FILES:
            continue
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if name == "evidence.jsonl":
            c.evidence_present = True
            c.parse_evidence_jsonl(text)
            continue
        if name == "pstore.txt":
            stripped = text.strip()
            if stripped and stripped.lower() != "none":
                c.pstore_non_empty = True
            continue
        if name in ("sp16-audio-snapshot", "sp16-audio-snapshot.txt"):
            ssi_sum = 0
            for line in text.splitlines():
                parts = line.strip().replace(":", " ").split()
                if len(parts) < 2:
                    continue
                key_tok = parts[0].lower()
                val_num = _number(parts[1])
                if val_num is None:
                    continue
                iv = int(val_num)
                if key_tok == "errors":
                    c.cyclic_errors = max(c.cyclic_errors, iv)
                elif key_tok.endswith(".tue0") or key_tok.endswith(".roe0"):
                    ssi_sum += iv
            if ssi_sum > 0:
                c.ssi_fifo_errors = max(c.ssi_fifo_errors, ssi_sum)
            continue
        if name == "sp16-app-status.json":
            try:
                obj = _json_loads(text)
            except (json.JSONDecodeError, ValueError):
                c.evidence_parse_errors += 1
                continue
            if not isinstance(obj, dict):
                c.evidence_parse_errors += 1
                continue
            c.walk(obj)
            continue
        if name == "usb_b_midi_stress.json":
            try:
                obj = _json_loads(text)
            except (json.JSONDecodeError, ValueError):
                c.evidence_parse_errors += 1
                continue
            if isinstance(obj, dict):
                if isinstance(obj.get("status"), str):
                    c.midi_status = obj["status"].strip().lower()
                c.walk(obj)
            else:
                c.evidence_parse_errors += 1
            continue
        if name.endswith(".jsonl"):
            for line in text.splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    c.walk(_json_loads(line))
                except (json.JSONDecodeError, ValueError):
                    c.evidence_parse_errors += 1
                    continue
            continue
        if name.endswith(".json"):
            try:
                c.walk(_json_loads(text))
            except (json.JSONDecodeError, ValueError):
                c.evidence_parse_errors += 1
            continue
        if "pioneer" in name or name in ("pu_stats", "pioneer_pu_stats"):
            c.parse_pioneer_text(text)
            continue
        if "dmesg" in name:
            c.xruns = max(c.xruns, text.lower().count("xrun"))
        if "on_count" in text and ":" in text:
            c.parse_pioneer_text(text)
    return c


def _non_pass_evidence_phases(col: Collector):
    non_pass = []
    for p in col.evidence_phases:
        status = p.get("status")
        grade = p.get("grade")
        total_fail = _number(p.get("total_fail"))
        status_ok = isinstance(status, str) and status.strip().upper() == "PASS"
        grade_norm = grade.strip().upper() if isinstance(grade, str) else None
        grade_ok = grade_norm not in ("S", "FAIL")
        total_fail_ok = total_fail is None or total_fail <= 0
        if not (status_ok and grade_ok and total_fail_ok):
            phase_name = str(p.get("phase") or "unknown")
            if not status_ok:
                status_str = (
                    status.strip().upper() if isinstance(status, str) and status.strip() else "UNKNOWN"
                )
            elif not grade_ok:
                status_str = f"GRADE:{grade_norm}"
            else:
                status_str = f"TOTAL_FAIL:{int(total_fail)}"
            non_pass.append(f"{phase_name}:{status_str}")
    return non_pass


def grade_result(col: Collector, perc):
    critical = False
    if perc["max"] and float(perc["max"]) > BUDGET_US:
        critical = True
    if col.rt_p99_us > BUDGET_US or col.rt_max_us > BUDGET_US:
        critical = True
    if perc["p99_9"] and float(perc["p99_9"]) > BUDGET_US:
        critical = True
    if col.xruns > 0:
        critical = True
    if col.ssi_fifo_errors > 0:
        critical = True
    if col.cyclic_errors > 0:
        critical = True
    if col.rt_allocs > 0:
        critical = True
    if col.peak_rss_mib > RSS_LIMIT_MIB:
        critical = True
    if col.peak_soc_temp_c >= TEMP_FAIL_C:
        critical = True
    if perc["count"] == 0:
        critical = True
    if col.missing_required:
        critical = True
    if col.collection_failures:
        critical = True
    if col.pstore_non_empty:
        critical = True
    if col.evidence_parse_errors > 0:
        critical = True
    if col.evidence_present and not col.evidence_phases and col.evidence_grade is None:
        critical = True
    if col.evidence_fail_phases:
        critical = True
    if col.evidence_total_fail > 0:
        critical = True
    if col.evidence_grade is not None and col.evidence_grade not in ("H", "EMU"):
        critical = True
    if col.midi_status is not None and col.midi_status != "pass":
        critical = True
    if critical:
        return "S"
    if col.evidence_grade is not None and col.evidence_grade != "H":
        return col.evidence_grade
    if _non_pass_evidence_phases(col):
        return "EMU"
    if col.peak_soc_temp_c > TEMP_WARN_C:
        return "EMU"
    return "H"


def _is_incomplete_failure(failure: str) -> bool:
    return failure in ("no_samples", "no_latency_samples") or failure.startswith(
        ("missing_required:", "collection_failures:")
    )


def build_summary(col: Collector, root: Path, allow_incomplete: bool = False):
    perc = compute_percentiles(col.latencies)
    grade = grade_result(col, perc)
    failures = []
    if perc["count"] == 0:
        failures.append("no_latency_samples")
    for name in col.missing_required:
        failures.append("missing_required:" + name)
    if col.collection_failures:
        failures.append("collection_failures:" + str(len(col.collection_failures)))
    if col.pstore_non_empty:
        failures.append("pstore_oops_present")
    if col.evidence_parse_errors > 0:
        failures.append("evidence_parse_errors:" + str(col.evidence_parse_errors))
    if col.evidence_present and not col.evidence_phases and col.evidence_grade is None:
        failures.append("evidence_empty")
    if col.evidence_fail_phases:
        failures.append("evidence_fail:" + ",".join(col.evidence_fail_phases))
    non_pass_phases = _non_pass_evidence_phases(col)
    if non_pass_phases:
        failures.append("evidence_non_pass:" + ",".join(non_pass_phases))
    if col.evidence_total_fail > 0:
        failures.append("evidence_total_fail:" + str(col.evidence_total_fail))
    if col.evidence_grade is not None and col.evidence_grade != "H":
        failures.append("evidence_grade:" + col.evidence_grade)
    if col.xruns > 0:
        failures.append("xruns:" + str(col.xruns))
    if col.ssi_fifo_errors > 0:
        failures.append("ssi_fifo_errors:" + str(col.ssi_fifo_errors))
    if col.cyclic_errors > 0:
        failures.append("cyclic_errors:" + str(col.cyclic_errors))
    if col.rt_allocs > 0:
        failures.append("rt_allocs:" + str(col.rt_allocs))
    if col.peak_rss_mib > RSS_LIMIT_MIB:
        failures.append("peak_rss_over_budget:" + str(col.peak_rss_mib))
    if col.peak_soc_temp_c >= TEMP_FAIL_C:
        failures.append("peak_temp_at_or_over_fail:" + str(col.peak_soc_temp_c))
    if perc["max"] > BUDGET_US or perc["p99_9"] > BUDGET_US:
        failures.append("latency_over_budget")
    if col.rt_p99_us > BUDGET_US or col.rt_max_us > BUDGET_US:
        failures.append("rt_latency_over_budget")
    if col.midi_status is not None and col.midi_status != "pass":
        failures.append("midi_status:" + str(col.midi_status))
    hard_failures = [f for f in failures if not _is_incomplete_failure(f)]
    exit_code = 0 if (not failures or (allow_incomplete and not hard_failures)) else 1
    sp_sha = _git_sha(_repo_root())
    nk_sha = _newkernel_sha()
    summary = {
        "grade": grade,
        "exit_code": exit_code,
        "failures": failures,
        "incomplete": bool(
            perc["count"] == 0 or col.missing_required or col.collection_failures
        ),
        "sp16live_sha": sp_sha,
        "newkernel_sha": nk_sha,
        "samples": perc["count"],
        "rt_p99_us": col.rt_p99_us,
        "rt_max_us": col.rt_max_us,
        "latency_us": {
            "p50": perc["p50"],
            "p95": perc["p95"],
            "p99": perc["p99"],
            "p99_9": perc["p99_9"],
            "max": perc["max"],
            "budget_us": BUDGET_US,
        },
        "latency_pct_budget": {
            "p50": pct_of_budget(perc["p50"]),
            "p95": pct_of_budget(perc["p95"]),
            "p99": pct_of_budget(perc["p99"]),
            "p99_9": pct_of_budget(perc["p99_9"]),
            "max": pct_of_budget(perc["max"]),
        },
        "xruns": col.xruns,
        "ssi_fifo_errors": col.ssi_fifo_errors,
        "cyclic_errors": col.cyclic_errors,
        "rt_allocs": col.rt_allocs,
        "peak_rss_mib": col.peak_rss_mib,
        "rss_limit_mib": RSS_LIMIT_MIB,
        "peak_soc_temp_c": col.peak_soc_temp_c,
        "temp_warn_c": TEMP_WARN_C,
        "temp_fail_c": TEMP_FAIL_C,
        "pstore_non_empty": col.pstore_non_empty,
        "evidence_parse_errors": col.evidence_parse_errors,
        "evidence_grade": col.evidence_grade,
        "evidence_fail_phases": col.evidence_fail_phases,
        "missing_required": col.missing_required,
        "midi_status": col.midi_status,
        "midi_jitter_p99_us": col.midi_jitter_p99_us,
        "pd_pu": {
            "on_count": col.on_count,
            "off_count": col.off_count,
            "pdn_timeouts": col.pdn_timeouts,
        },
    }
    return summary


def markdown_row(summary):
    ts = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    L = summary["latency_us"]
    P = summary["latency_pct_budget"]
    return (
        f"| {ts} | {summary['grade']} | `{summary['sp16live_sha'][:12]}` | "
        f"`{summary['newkernel_sha'][:12]}` | "
        f"p50={L['p50']}us ({P['p50']}%) | p95={L['p95']}us ({P['p95']}%) | "
        f"p99={L['p99']}us ({P['p99']}%) | p99.9={L['p99_9']}us ({P['p99_9']}%) | "
        f"max={L['max']}us ({P['max']}%) | xruns={summary['xruns']} | "
        f"ssi_fifo_errors={summary['ssi_fifo_errors']} | cyclic_errors={summary['cyclic_errors']} | "
        f"rt_allocs={summary['rt_allocs']} | peak_rss={summary['peak_rss_mib']}MiB/{RSS_LIMIT_MIB} | "
        f"peak_temp={summary['peak_soc_temp_c']}C | "
        f"pd_pu on={summary['pd_pu']['on_count']} off={summary['pd_pu']['off_count']} "
        f"pdn_timeouts={summary['pd_pu']['pdn_timeouts']} |"
    )


def append_markdown(root: Path, row: str, md_out: Path | None = None):
    if md_out is None:
        md_out = root / "telemetry-results.md"
    md_out.parent.mkdir(parents=True, exist_ok=True)
    if not md_out.exists():
        header = (
            "| timestamp_utc | grade | sp16live_sha | newkernel_sha | latency | xruns | "
            "ssi_fifo_errors | cyclic_errors | rt_allocs | peak_rss | peak_temp | pd_pu |\n"
            "|---|---|---|---|---|---|---|---|---|---|---|---|\n"
        )
        with md_out.open("a", encoding="utf-8", newline="\n") as f:
            f.write(header)
    with md_out.open("a", encoding="utf-8", newline="\n") as f:
        f.write(row + "\n")
    return md_out


def run_analysis(root: Path, json_mode: bool, md_out: Path | None, allow_incomplete: bool = False):
    col = collect_from_dir(root)
    summary = build_summary(col, root, allow_incomplete)
    row = markdown_row(summary)
    md_path = None
    try:
        md_path = append_markdown(root, row, md_out)
    except OSError as exc:
        if not json_mode:
            print(f"markdown: unavailable ({type(exc).__name__})", file=sys.stderr)
    try:
        (root / "telemetry-summary.json").write_text(
            json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
    except OSError:
        pass
    if json_mode:
        print(json.dumps(summary, sort_keys=True))
    else:
        print(row)
        if md_path is not None:
            print(f"markdown: {md_path}")
    return summary


def _write_complete_passing_dataset(root: Path, latencies):
    (root / "evidence.jsonl").write_text(
        "\n".join(
            [
                json.dumps({"phase": "P5", "status": "PASS", "grade": "H",
                            "metrics": {"xruns": "0", "ssi_faults": "0", "rt_allocs": "0"}}),
                json.dumps({"summary": True, "total_pass": 1, "total_fail": 0,
                            "total_skip": 0, "grade": "H"}),
            ]
        ) + "\n",
        encoding="utf-8",
    )
    (root / "SUMMARY.md").write_text(
        "# Bare-Metal Suite Summary\n\n- Totals: PASS=1 WARN=0 FAIL=0 SKIP=0\n- Grade: H\n",
        encoding="utf-8",
    )
    (root / "sp16-app-status.json").write_text(
        json.dumps({
            "app": "sp16live", "version": "0.1.0", "unit": "sp16", "screen": "home",
            "render_backend": "gles2", "audio_rate": 44100, "audio_period": 64,
            "xruns": 0, "ssi_faults": 0, "rt_p99_us": 1200, "rt_max_us": 1400,
            "rss_mib": 512, "budget_mib": 832, "soc_temp_c": 60.0, "uptime_s": 10,
            "panel_crc_errors": 0, "thermal_status": "ok", "eth0_carrier": True,
        }),
        encoding="utf-8",
    )
    telemetry_lines = []
    for i in range(3):
        rec = {
            "ts_us": 1000 + i, "kind": "AudioTick", "dsp_load_pct": 50,
            "xrun_count": 0, "temp_mc": 60000, "ram_used_mib": 512,
            "active_voices": 4, "code": 0,
        }
        if i == 0:
            rec["rt_latency_us"] = latencies
        telemetry_lines.append(json.dumps(rec))
    (root / "sp16live-0.jsonl").write_text("\n".join(telemetry_lines) + "\n", encoding="utf-8")
    (root / "dmesg.txt").write_text("audio subsystem nominal\n", encoding="utf-8")
    (root / "pstore.txt").write_text("", encoding="utf-8")
    (root / "pioneer_PU_stats").write_text(
        "on_count: 7\noff_count: 4\npdn_timeouts: 1\nis_on: 1\n", encoding="utf-8"
    )
    (root / "usb_b_midi_stress.json").write_text(
        json.dumps({"status": "pass", "jitter": {"p99_us": 42.0}}), encoding="utf-8"
    )


def self_test():
    latencies = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 1000, 1400]
    with tempfile.TemporaryDirectory(prefix="sp16-analyze-selftest-pass-") as td:
        root = Path(td)
        _write_complete_passing_dataset(root, latencies)
        col = collect_from_dir(root)
        perc = compute_percentiles(col.latencies)
        s = sorted(latencies)

        def nr(frac):
            r = math.ceil(frac * len(s))
            r = min(max(r, 1), len(s))
            return s[r - 1]

        assert perc["count"] == len(s), perc["count"]
        assert perc["p50"] == nr(0.50), (perc["p50"], nr(0.50))
        assert perc["p95"] == nr(0.95), (perc["p95"], nr(0.95))
        assert perc["p99"] == nr(0.99), (perc["p99"], nr(0.99))
        assert perc["p99_9"] == nr(0.999), (perc["p99_9"], nr(0.999))
        assert perc["max"] == max(s), (perc["max"], max(s))
        assert col.rt_p99_us == 1200 and col.rt_max_us == 1400
        assert col.xruns == 0 and col.ssi_fifo_errors == 0 and col.rt_allocs == 0
        assert col.peak_rss_mib == 512, col.peak_rss_mib
        assert col.peak_soc_temp_c == 60.0, col.peak_soc_temp_c
        assert col.on_count == 7 and col.off_count == 4 and col.pdn_timeouts == 1
        assert col.midi_status == "pass" and col.midi_jitter_p99_us == 42.0
        assert col.evidence_grade == "H" and col.evidence_fail_phases == []
        assert col.missing_required == [] and col.collection_failures == []

        lat_alt = Collector()
        lat_alt.walk({"latencies": [11, 22, 33], "rt_p99_us": 1400})
        assert lat_alt.latencies == [11, 22, 33] and lat_alt.rt_p99_us == 1400

        summary = build_summary(col, root)
        assert summary["grade"] == "H", summary["grade"]
        assert summary["exit_code"] == 0, summary["failures"]
        assert summary["samples"] == len(s)
        assert summary["latency_pct_budget"]["max"] == pct_of_budget(max(s))
        assert main([str(root), "--json"]) == 0
        assert main([str(root)]) == 0
        md_file = root / "telemetry-results.md"
        content = md_file.read_text(encoding="utf-8")
        assert content.count("| timestamp_utc | grade |") == 1, "header not once"
        assert len(content.strip().splitlines()) >= 4

    with tempfile.TemporaryDirectory(prefix="sp16-analyze-selftest-empty-") as td:
        empty_root = Path(td)
        empty_summary = collect_from_dir(empty_root)
        assert empty_summary.latencies == []
        empty_result = build_summary(empty_summary, empty_root)
        assert empty_result["samples"] == 0
        assert empty_result["grade"] != "H", empty_result["grade"]
        assert main([str(empty_root), "--json"]) != 0
        assert main([str(empty_root), "--json", "--allow-incomplete"]) == 0
        assert build_summary(empty_summary, empty_root, True)["grade"] != "H"

    with tempfile.TemporaryDirectory(prefix="sp16-analyze-selftest-fail-") as td:
        fail_root = Path(td)
        (fail_root / "evidence.jsonl").write_text(
            json.dumps({"phase": "P4", "status": "FAIL", "grade": "S"}) + "\n",
            encoding="utf-8",
        )
        (fail_root / "sp16-app-status.json").write_text(
            json.dumps({"xruns": 3, "ssi_faults": 1, "rt_p99_us": 1200,
                        "rt_max_us": 1400, "rss_mib": 900, "soc_temp_c": 78.0}),
            encoding="utf-8",
        )
        (fail_root / "dmesg.txt").write_text("audio nominal\n", encoding="utf-8")
        (fail_root / "pstore.txt").write_text("", encoding="utf-8")
        fail_result = build_summary(collect_from_dir(fail_root), fail_root)
        assert fail_result["grade"] == "S"
        assert fail_result["xruns"] == 3
        assert fail_result["ssi_fifo_errors"] == 1
        assert fail_result["peak_rss_mib"] == 900
        assert fail_result["peak_soc_temp_c"] >= TEMP_FAIL_C
        assert fail_result["evidence_fail_phases"] == ["P4"]
        assert main([str(fail_root), "--json"]) != 0
        assert main([str(fail_root), "--json", "--allow-incomplete"]) != 0

    with tempfile.TemporaryDirectory(prefix="sp16-analyze-selftest-hil-") as td:
        hil_root = Path(td)
        (hil_root / "evidence.jsonl").write_text(
            "\n".join(
                [
                    json.dumps({
                        "phase": "P4",
                        "status": "PASS",
                        "grade": "H",
                        "duration_ms": 4,
                        "metrics": {"rt_p99_us": "320", "rt_max_us": "410"},
                        "rt_latency_us": [120, 150, 180, 210, 320, 410],
                        "notes": "3-domain MIDI RT checks PASS",
                    }),
                    json.dumps({
                        "summary": True,
                        "sp16live_version": "0.1.0",
                        "timestamp_unix_s": 1700000000,
                        "total_pass": 1,
                        "total_warn": 0,
                        "total_fail": 0,
                        "total_skip": 0,
                        "skip": 0,
                        "grade": "H",
                    }),
                ]
            ) + "\n",
            encoding="utf-8",
        )
        (hil_root / "sp16-app-status.json").write_text(
            json.dumps({
                "app": "sp16live", "version": "0.1.0", "unit": "sp16", "screen": "Home",
                "render_backend": "gles2", "audio_rate": 44100, "audio_period": 64,
                "xruns": 0, "ssi_faults": 0, "rt_p99_us": 320, "rt_max_us": 410,
                "rss_mib": 240, "budget_mib": 832, "soc_temp_c": 54.0, "uptime_s": 30,
                "panel_crc_errors": 0, "thermal_status": "normal", "eth0_carrier": False,
            }),
            encoding="utf-8",
        )
        (hil_root / "dmesg.txt").write_text("audio subsystem nominal\n", encoding="utf-8")
        (hil_root / "pstore.txt").write_text("", encoding="utf-8")
        (hil_root / "sp16-audio-snapshot").write_text(
            "errors: 0\nssi1.tue0: 0\nssi1.roe0: 0\n", encoding="utf-8"
        )
        (hil_root / "collection-failures.jsonl").write_text("", encoding="utf-8")
        hil_summary = build_summary(collect_from_dir(hil_root), hil_root)
        assert hil_summary["grade"] == "H", hil_summary
        assert hil_summary["exit_code"] == 0, hil_summary["failures"]
        assert hil_summary["samples"] == 6, hil_summary["samples"]
        assert hil_summary["rt_p99_us"] == 320
        assert hil_summary["rt_max_us"] == 410
        assert main([str(hil_root), "--json"]) == 0

    print(json.dumps({"status": "pass", "mode": "self-test"}))
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description="Analyze collected SP-16 telemetry")
    parser.add_argument("dir", nargs="?", default=".", help="Collected telemetry directory")
    parser.add_argument("--dir", dest="dir_opt", default=None, help="Collected telemetry directory")
    parser.add_argument("--json", action="store_true", help="Emit JSON summary to stdout")
    parser.add_argument("--md-out", default=None, help="Markdown output path")
    parser.add_argument("--out", dest="md_out", default=None, help="Markdown output path (alias)")
    parser.add_argument("--allow-incomplete", action="store_true",
                        help="Do not fail on incomplete/missing telemetry (grade remains S)")
    parser.add_argument("--self-test", action="store_true", help="Run built-in self-test")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()

    root = Path(args.dir_opt or args.dir).resolve()
    md_out = Path(args.md_out).resolve() if args.md_out else None
    summary = run_analysis(root, args.json, md_out, args.allow_incomplete)
    return summary["exit_code"]


if __name__ == "__main__":
    sys.exit(main())

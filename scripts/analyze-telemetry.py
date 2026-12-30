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

SP16LIVE_SHA = None
NEWKERNEL_SHA = None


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
    rank = (int(frac * n * 1000) + 999) // 1000  # ceil(frac*n) via integer-ish
    # Use exact ceil to avoid float drift:
    import math as _m
    rank = _m.ceil(frac * n)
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
        return round((float(value) / BUDGET_US) * 100.0, 2)
    except (TypeError, ValueError, ZeroDivisionError):
        return 0.0


class Collector:
    def __init__(self):
        self.latencies = []
        self.xruns = 0
        self.ssi_fifo_errors = 0
        self.cyclic_errors = 0
        self.rt_allocs = 0
        self.peak_rss_mib = 0
        self.peak_soc_temp_c = 0.0
        self.on_count = 0
        self.off_count = 0
        self.pdn_timeouts = 0
        self.samples_extra = 0

    def add_latency(self, v):
        try:
            self.latencies.append(v)
        except Exception:
            pass

    def merge_scalar(self, key, value):
        kl = key.lower()
        if kl == "xruns":
            self.xruns += int(value)
        elif kl in ("ssi_fifo_errors", "ssi_faults", "fifo_errors"):
            self.ssi_fifo_errors += int(value)
        elif kl == "cyclic_errors":
            self.cyclic_errors += int(value)
        elif kl in ("rt_allocs", "rt_alloc_count", "rt_allocations", "rt_alloc"):
            self.rt_allocs += int(value)
        elif kl == "rss_mib":
            self.peak_rss_mib = max(self.peak_rss_mib, int(value))
        elif kl == "soc_temp_c":
            try:
                self.peak_soc_temp_c = max(self.peak_soc_temp_c, float(value))
            except (TypeError, ValueError):
                pass
        elif kl == "on_count":
            self.on_count = max(self.on_count, int(value))
        elif kl == "off_count":
            self.off_count = max(self.off_count, int(value))
        elif kl == "pdn_timeouts":
            self.pdn_timeouts = max(self.pdn_timeouts, int(value))

    def walk(self, obj):
        if isinstance(obj, dict):
            for k, v in obj.items():
                kl = str(k).lower()
                if kl == "rt_latency_us" and isinstance(v, list):
                    for item in v:
                        if isinstance(item, bool):
                            continue
                        if isinstance(item, (int, float)):
                            self.latencies.append(item)
                        elif isinstance(item, dict) and "us" in item:
                            try:
                                self.latencies.append(item["us"])
                            except Exception:
                                pass
                elif kl == "latencies" and isinstance(v, list) and all(isinstance(x, (int, float)) and not isinstance(x, bool) for x in v):
                    # only treat as latency if key hints
                    pass
                elif kl in ("rt_latency_us",):
                    pass
                else:
                    if isinstance(v, (int, float, str, bool)) and not isinstance(v, bool) or isinstance(v, bool):
                        if isinstance(v, bool):
                            pass
                        else:
                            # attempt scalar merge for known keys
                            if kl in ("xruns", "ssi_fifo_errors", "ssi_faults", "fifo_errors",
                                      "cyclic_errors", "rt_allocs", "rt_alloc_count",
                                      "rt_allocations", "rt_alloc", "rss_mib", "soc_temp_c",
                                      "on_count", "off_count", "pdn_timeouts"):
                                try:
                                    self.merge_scalar(kl, v)
                                except (TypeError, ValueError):
                                    pass
                            # pd_pu nested
                            if kl == "pd_pu" and isinstance(v, dict):
                                self.walk(v)
                    if isinstance(v, (dict, list)):
                        self.walk(v)
        elif isinstance(obj, list):
            for item in obj:
                self.walk(item)

    def parse_pioneer_text(self, text):
        for line in text.splitlines():
            if ":" in line:
                key, _, val = line.partition(":")
                key = key.strip().lower()
                val = val.strip()
                # extract first number
                num = ""
                for ch in val:
                    if ch.isdigit():
                        num += ch
                    elif num:
                        break
                if not num:
                    continue
                iv = int(num)
                if key == "on_count":
                    self.on_count = max(self.on_count, iv)
                elif key == "off_count":
                    self.off_count = max(self.off_count, iv)
                elif key == "pdn_timeouts":
                    self.pdn_timeouts = max(self.pdn_timeouts, iv)


def collect_from_dir(root: Path) -> Collector:
    c = Collector()
    if not root.exists():
        return c
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        name = path.name.lower()
        if name in ("telemetry-summary.json", "telemetry-results.md"):
            continue
        # JSONL
        if name.endswith(".jsonl"):
            try:
                for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
                    line = line.strip()
                    if not line:
                        continue
                    try:
                        obj = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    c.walk(obj)
            except OSError:
                pass
            continue
        # JSON
        if name.endswith(".json"):
            try:
                obj = json.loads(path.read_text(encoding="utf-8", errors="replace"))
            except (json.JSONDecodeError, OSError):
                obj = None
            if obj is not None:
                c.walk(obj)
            continue
        # pioneer text
        if "pioneer" in name or name in ("pu_stats", "pioneer_pu_stats"):
            try:
                c.parse_pioneer_text(path.read_text(encoding="utf-8", errors="replace"))
            except OSError:
                pass
            continue
        # any text file containing on_count:
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        if "on_count" in text and ":" in text:
            c.parse_pioneer_text(text)
        # dmesg xrun counting
        if "dmesg" in name:
            low = text.lower()
            c.xruns += low.count("xrun")
    return c


def grade_result(col: Collector, perc):
    critical = False
    if perc["max"] and float(perc["max"]) > BUDGET_US:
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
    if col.peak_soc_temp_c > TEMP_FAIL_C:
        critical = True
    if critical:
        return "S"
    warn = False
    if col.peak_soc_temp_c > TEMP_WARN_C:
        warn = True
    if warn:
        return "EMU"
    return "H"


def build_summary(col: Collector, root: Path):
    perc = compute_percentiles(col.latencies)
    grade = grade_result(col, perc)
    sp_sha = _git_sha(_repo_root())
    nk_sha = _newkernel_sha()
    summary = {
        "grade": grade,
        "sp16live_sha": sp_sha,
        "newkernel_sha": nk_sha,
        "samples": perc["count"],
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


def run_analysis(root: Path, json_mode: bool, md_out: Path | None):
    col = collect_from_dir(root)
    summary = build_summary(col, root)
    row = markdown_row(summary)
    md_path = append_markdown(root, row, md_out)
    # write json summary file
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
        print(f"markdown: {md_path}")
    return summary


def self_test():
    with tempfile.TemporaryDirectory(prefix="sp16-analyze-selftest-") as td:
        root = Path(td)
        # synthetic JSONL
        latencies = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 1000, 1400]
        jsonl = root / "evidence.jsonl"
        lines = []
        lines.append(json.dumps({"phase": "P5", "status": "PASS", "grade": "H",
                                "rt_latency_us": latencies, "xruns": 0,
                                "ssi_fifo_errors": 0, "cyclic_errors": 0,
                                "rt_allocs": 0}))
        lines.append(json.dumps({"summary": True, "total_pass": 1, "total_fail": 0,
                                "grade": "H", "rt_latency_us": [1450]}))
        jsonl.write_text("\n".join(lines) + "\n", encoding="utf-8")
        # AppStatusSnapshot JSON
        status = {
            "app": "sp16live", "version": "0.1.0", "unit": "sp16", "screen": "home",
            "render_backend": "auto", "audio_rate": 48000, "audio_period": 256,
            "xruns": 2, "ssi_faults": 3, "rt_p99_us": 1200, "rt_max_us": 1400,
            "rss_mib": 512, "budget_mib": 832, "soc_temp_c": 60.0, "uptime_s": 10,
            "panel_crc_errors": 0, "thermal_status": "ok", "eth0_carrier": True,
        }
        (root / "sp16-app-status.json").write_text(json.dumps(status), encoding="utf-8")
        # pioneer PU stats
        (root / "pioneer_PU_stats").write_text(
            "on_count: 7\noff_count: 4\npdn_timeouts: 1\nis_on: 1\n", encoding="utf-8"
        )
        # usb midi stress json
        (root / "usb_b_midi_stress.json").write_text(
            json.dumps({"status": "pass", "jitter": {"p99_us": 42.0}}), encoding="utf-8"
        )

        # First run
        col1 = collect_from_dir(root)
        perc1 = compute_percentiles(col1.latencies)
        # exact percentile math assertions
        s = sorted(latencies + [1450])
        # nearest-rank
        def nr(frac):
            r = math.ceil(frac * len(s))
            r = min(max(r, 1), len(s))
            return s[r - 1]
        assert perc1["p50"] == nr(0.50), (perc1["p50"], nr(0.50))
        assert perc1["p95"] == nr(0.95), (perc1["p95"], nr(0.95))
        assert perc1["p99"] == nr(0.99), (perc1["p99"], nr(0.99))
        assert perc1["p99_9"] == nr(0.999), (perc1["p99_9"], nr(0.999))
        assert perc1["max"] == max(s), (perc1["max"], max(s))
        # scalars aggregated
        assert col1.xruns == 2, col1.xruns
        assert col1.ssi_fifo_errors == 3, col1.ssi_fifo_errors
        assert col1.peak_rss_mib == 512, col1.peak_rss_mib
        assert col1.peak_soc_temp_c == 60.0, col1.peak_soc_temp_c
        assert col1.on_count == 7 and col1.off_count == 4 and col1.pdn_timeouts == 1

        # Run analyzer end-to-end (append-only check: run twice)
        run_analysis(root, False, None)
        run_analysis(root, True, None)
        md_file = root / "telemetry-results.md"
        assert md_file.exists()
        content = md_file.read_text(encoding="utf-8")
        # header present once
        assert content.count("| timestamp_utc | grade |") == 1, "header not once"
        # two data rows (lines starting with | and containing grade)
        data_rows = [ln for ln in content.splitlines() if ln.startswith("| ") and " | H | " in ln or " | S | " in ln or " | EMU | " in ln]
        # count rows by grade token
        grade_rows = [ln for ln in content.splitlines() if ln.startswith("| 2") or ln.startswith("| 20")]
        # simpler: count lines after header
        lines_md = content.strip().splitlines()
        assert len(lines_md) >= 4, lines_md  # header + separator + 2 rows
        # append-only: row count increased
        assert content.count("\n| ") >= 2

        # threshold checks: grade should be S due to xruns=2
        summary = build_summary(col1, root)
        assert summary["grade"] == "S", summary["grade"]

        # JSON output validity
        # recompute clean grade for no-xrun scenario by simulating
        col2 = Collector()
        col2.latencies = list(latencies)
        col2.peak_soc_temp_c = 60.0
        col2.peak_rss_mib = 512
        s2 = build_summary(col2, root)
        assert s2["grade"] == "H", s2["grade"]

        # percent of budget
        assert summary["latency_pct_budget"]["max"] == pct_of_budget(max(s))

    print(json.dumps({"status": "pass", "mode": "self-test"}))
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description="Analyze collected SP-16 telemetry")
    parser.add_argument("dir", nargs="?", default=".", help="Collected telemetry directory")
    parser.add_argument("--dir", dest="dir_opt", default=None, help="Collected telemetry directory")
    parser.add_argument("--json", action="store_true", help="Emit JSON summary to stdout")
    parser.add_argument("--md-out", default=None, help="Markdown output path")
    parser.add_argument("--out", dest="md_out", default=None, help="Markdown output path (alias)")
    parser.add_argument("--self-test", action="store_true", help="Run built-in self-test")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()

    root = Path(args.dir_opt or args.dir).resolve()
    md_out = Path(args.md_out).resolve() if args.md_out else None
    run_analysis(root, args.json, md_out)
    return 0


if __name__ == "__main__":
    sys.exit(main())

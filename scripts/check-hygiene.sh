#!/usr/bin/env bash
# Deterministic static hygiene, clean-room (INV-FW-03), no_std, LF, and SP-16
# hardware safety gate for labestiaroot/sp16live.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"

python3 - "${REPO_ROOT}" <<'PY'
from __future__ import annotations

import pathlib
import re
import subprocess
import sys

repo_root = pathlib.Path(sys.argv[1]).resolve()
errors: list[str] = []

SKIP_DIRS = {
    ".git",
    ".gemini",
    ".orch",
    "target",
    "mutants.out",
    "dist",
    "node_modules",
    "__pycache__",
}

TEXT_EXTENSIONS = {
    ".rs",
    ".c",
    ".h",
    ".cc",
    ".cpp",
    ".hpp",
    ".sh",
    ".ps1",
    ".py",
    ".yml",
    ".yaml",
    ".toml",
    ".md",
    ".ini",
    ".conf",
    ".txt",
    ".json",
    ".html",
    ".css",
    ".js",
    ".svg",
}


def iter_repo_files(base: pathlib.Path):
    if not base.exists():
        return
    for path in sorted(base.rglob("*")):
        if not path.is_file():
            continue
        rel_parts = path.relative_to(repo_root).parts
        if any(part in SKIP_DIRS for part in rel_parts):
            continue
        yield path


def read_text_utf8(path: pathlib.Path) -> str | None:
    try:
        raw = path.read_bytes()
    except OSError as exc:
        errors.append(f"io: unable to read {path.relative_to(repo_root).as_posix()}: {exc}")
        return None
    if b"\x00" in raw:
        return None
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        return raw.decode("utf-8", errors="replace")


# ---------------------------------------------------------------------------
# 1. Pure LF line endings across scripts/, .github/, packaging/, crates/,
#    native/, docs/, and site/ (all text files; binary media skipped cleanly)
# ---------------------------------------------------------------------------
for lf_dir in ("scripts", ".github", "packaging", "crates", "native", "docs", "site"):
    base = repo_root / lf_dir
    for path in iter_repo_files(base):
        if path.suffix.lower() not in TEXT_EXTENSIONS and path.name not in {"Dockerfile", "Makefile"}:
            continue
        raw = path.read_bytes()
        if b"\x00" in raw:
            continue
        if b"\r" in raw:
            rel = path.relative_to(repo_root).as_posix()
            errors.append(f"lf-check: CR/CRLF byte detected in {rel}")

# Root-level tracked text files (Cargo.toml, README.md, CHANGELOG.md, etc.).
root_tracked_files: list[pathlib.Path] = []
try:
    tracked = subprocess.run(
        ["git", "-C", str(repo_root), "ls-files", "-z"],
        check=True,
        capture_output=True,
    ).stdout
    for entry in tracked.split(b"\x00"):
        if not entry or b"/" in entry:
            continue
        name = entry.decode("utf-8", errors="replace")
        path = repo_root / name
        if path.is_file():
            root_tracked_files.append(path)
except (OSError, subprocess.CalledProcessError):
    root_tracked_files = [
        p for p in sorted(repo_root.iterdir()) if p.is_file() and not p.name.startswith(".")
    ]

for path in sorted(set(root_tracked_files)):
    raw = path.read_bytes()
    if b"\x00" in raw:
        continue
    if b"\r" in raw:
        rel = path.relative_to(repo_root).as_posix()
        errors.append(f"lf-check: CR/CRLF byte detected in {rel}")


# ---------------------------------------------------------------------------
# 2. .agents/rules/*.md globs must be CSV string (never YAML sequence)
# ---------------------------------------------------------------------------
rules_dir = repo_root / ".agents" / "rules"
if rules_dir.is_dir():
    for rule_file in sorted(rules_dir.glob("*.md")):
        rel = rule_file.relative_to(repo_root).as_posix()
        text = read_text_utf8(rule_file)
        if text is None:
            continue
        lines = text.splitlines()
        if not lines or lines[0].strip() != "---":
            continue
        frontmatter: list[str] = []
        for line in lines[1:]:
            if line.strip() == "---":
                break
            frontmatter.append(line)
        for idx, line in enumerate(frontmatter):
            m = re.match(r"^globs\s*:\s*(.*)$", line)
            if not m:
                continue
            val = m.group(1).strip()
            if val.startswith("["):
                errors.append(f"agents-rule: {rel}:{idx + 2} globs must be CSV string, not YAML array")
            elif val == "":
                next_line = frontmatter[idx + 1] if idx + 1 < len(frontmatter) else ""
                if re.match(r"^\s*-\s+", next_line):
                    errors.append(f"agents-rule: {rel}:{idx + 2} globs must be CSV string, not YAML sequence")


# ---------------------------------------------------------------------------
# 3. #![no_std] enforcement on core crates
# ---------------------------------------------------------------------------
NO_STD_CRATES = ("sp16-core", "sp16-dsp", "sp16-seq", "sp16-hal-sys")


def strip_rust_comments_and_strings(src: str) -> str:
    out: list[str] = []
    i = 0
    n = len(src)
    block_depth = 0
    in_line_comment = False
    in_str = False
    raw_hashes: int | None = None

    while i < n:
        ch = src[i]
        nxt = src[i + 1] if i + 1 < n else ""

        if in_line_comment:
            if ch == "\n":
                in_line_comment = False
                out.append("\n")
            else:
                out.append(" ")
            i += 1
            continue

        if block_depth > 0:
            if ch == "/" and nxt == "*":
                block_depth += 1
                out.append("  ")
                i += 2
                continue
            if ch == "*" and nxt == "/":
                block_depth -= 1
                out.append("  ")
                i += 2
                continue
            out.append("\n" if ch == "\n" else " ")
            i += 1
            continue

        if raw_hashes is not None:
            if ch == '"':
                end_hashes = 0
                j = i + 1
                while j < n and src[j] == "#" and end_hashes < raw_hashes:
                    end_hashes += 1
                    j += 1
                if end_hashes == raw_hashes:
                    out.append(" " * (1 + raw_hashes))
                    raw_hashes = None
                    i = j
                    continue
            out.append("\n" if ch == "\n" else " ")
            i += 1
            continue

        if in_str:
            if ch == "\\" and i + 1 < n:
                out.append("  ")
                i += 2
                continue
            if ch == '"':
                in_str = False
            out.append("\n" if ch == "\n" else " ")
            i += 1
            continue

        if ch == "/" and nxt == "/":
            in_line_comment = True
            out.append("  ")
            i += 2
            continue
        if ch == "/" and nxt == "*":
            block_depth = 1
            out.append("  ")
            i += 2
            continue
        if ch == "r":
            j = i + 1
            while j < n and src[j] == "#":
                j += 1
            if j < n and src[j] == '"':
                raw_hashes = j - (i + 1)
                out.append(" " * (j - i + 1))
                i = j + 1
                continue
        if ch == '"':
            in_str = True
            out.append(" ")
            i += 1
            continue

        out.append(ch)
        i += 1

    return "".join(out)


def check_use_std_outside_cfg_test(rs_path: pathlib.Path) -> None:
    text = read_text_utf8(rs_path)
    if text is None:
        return
    clean = strip_rust_comments_and_strings(text)
    rel = rs_path.relative_to(repo_root).as_posix()

    brace_depth = 0
    pending_cfg_test = False
    cfg_test_depths: list[int] = []

    tokens = re.finditer(
        r"#\[\s*cfg\s*\(\s*test\s*\)\s*\]|\bextern\s+crate\s+std\b|\buse\s+std\s*::|::\s*std\s*::|[{}]|;",
        clean,
    )
    for tok in tokens:
        val = tok.group(0)
        if val.startswith("#["):
            pending_cfg_test = True
        elif val == "{":
            brace_depth += 1
            if pending_cfg_test:
                cfg_test_depths.append(brace_depth)
                pending_cfg_test = False
        elif val == "}":
            if cfg_test_depths and brace_depth == cfg_test_depths[-1]:
                cfg_test_depths.pop()
            brace_depth = max(0, brace_depth - 1)
        elif val == ";":
            if pending_cfg_test:
                pending_cfg_test = False
        else:
            in_test = pending_cfg_test or bool(cfg_test_depths)
            if not in_test:
                line_no = clean[: tok.start()].count("\n") + 1
                if "extern" in val:
                    culprit = "extern crate std"
                elif "use" in val:
                    culprit = "use std::"
                else:
                    culprit = "::std::"
                errors.append(
                    f"no_std: {rel}:{line_no} forbidden `{culprit}` outside #[cfg(test)]"
                )


for crate_name in NO_STD_CRATES:
    crate_src = repo_root / "crates" / crate_name / "src"
    lib_rs = crate_src / "lib.rs"
    if not lib_rs.is_file():
        errors.append(f"no_std: missing {lib_rs.relative_to(repo_root).as_posix()}")
        continue
    lib_text = read_text_utf8(lib_rs)
    if lib_text is not None:
        cleaned_lib = strip_rust_comments_and_strings(lib_text)
        if not re.search(r"#!\s*\[\s*no_std\s*\]", cleaned_lib):
            errors.append(
                f"no_std: {lib_rs.relative_to(repo_root).as_posix()} must declare #![no_std]"
            )
    for rs_file in sorted(crate_src.rglob("*.rs")):
        check_use_std_outside_cfg_test(rs_file)


# ---------------------------------------------------------------------------
# 4. Zero forbidden SP-16 hardware patterns in crates/, native/, scripts/, packaging/
# ---------------------------------------------------------------------------
SAFETY_ALLOW_MARKER = "safety-guard-literal"
_mcl_future = "MCL" + "_FUTURE"
_sys_bl = "/sys/class/" + "backlight/backlight"
_wdg_dev = "/dev/" + "watchdog"
_gpio_dev = "/dev/" + "gpiodrv"
_rdonly = "O_" + "RDONLY"
_wronly = "O_" + "WRONLY"
_rdwr = "O_" + "RDWR"
_zero_flash_devs = (
    r"(?:"
    + "/dev/" + r"mtd(?:block)?\d*"
    + r"|" + "/dev/" + r"ubi[0-9_a-z]*"
    + r"|" + "/dev/" + r"mmcblk0(?:p\d+|boot\d+|rpmb)?(?![a-zA-Z0-9_])"
    + r"|" + "/dev/" + r"subucom_spi0\.0\b"
    + r"|" + "/dev/" + r"ttymxc1\b"
    + r"|" + "/dev/" + r"(?:k?mem|port)\b"
    + r")"
)
_code_io_verbs = (
    r"(?:(?<![:.\w])\bopen(?:64|at)?\s*\(|\bOpenOptions\b|\bFile::(?:open|create)\b"
    + r"|\bfs::(?:write|read)\b|\bfopen\s*\()"
)
_shell_io_verbs = (
    r"(?:\bdd\s+[^\n]*\bof=|\bmkfs(?:\.\w+)?\b|\btee\s+|\bcat\s+[^\n]*>|(?:^|[\s;])>>?\s*"
    + r"|\b(?:cp|mv|install|truncate|ln)\s+|\bSet-Content\b|\bOut-File\b)"
)
HW_FORBIDDEN_COMMON: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("mcl_future", re.compile(r"\b" + _mcl_future + r"\b")),
    ("sysfs_backlight_oops", re.compile(re.escape(_sys_bl))),
    ("cdc_wr_reset_stall", re.compile(r"0x0*40017006\b", re.IGNORECASE)),
    ("snd_pcm_link_deadlock", re.compile(r"\bsnd_pcm_link\b")),
    (
        "watchdog_open",
        re.compile(
            r"(?:(?:open|OpenOptions|File::open|fopen)\b[^\n]*"
            + _wdg_dev
            + r"|"
            + _wdg_dev
            + r"[^\n]*(?:"
            + _rdonly
            + r"|"
            + _wronly
            + r"|"
            + _rdwr
            + r"|write|open))"
        ),
    ),
    (
        "gpiodrv_rdonly_or_rdwr",
        re.compile(
            r"(?:"
            + _gpio_dev
            + r"[^\n]*(?:"
            + _rdonly
            + r"|"
            + _rdwr
            + r")|(?:"
            + _rdonly
            + r"|"
            + _rdwr
            + r")[^\n]*"
            + _gpio_dev
            + r")"
        ),
    ),
    (
        "h05_power_cut_pin93",
        re.compile(
            r"\b(?:gpioget|gpioset)\b[^\n]*(?:"
            + "GPIO3" + "_IO29"
            + r"|" + "SABRESD_" + "POWER_OFF"
            + r"|gpiochip2\s+29\b|\b93\b)"
        ),
    ),
)
ZERO_FLASH_CODE_RE = re.compile(_code_io_verbs + r"[^\n]*" + _zero_flash_devs)
ZERO_FLASH_SHELL_RE = re.compile(_shell_io_verbs + r"[^\n]*" + _zero_flash_devs)
WATCHDOG_SHELL_RE = re.compile(
    r"\b(?:dd|echo|printf|tee|cp|mv|install)\b[^\n]*"
    + _wdg_dev
    + r"|>>?\s*"
    + _wdg_dev
)

for hw_dir in ("crates", "native", "scripts", "packaging"):
    for path in iter_repo_files(repo_root / hw_dir):
        ext = path.suffix.lower()
        if ext not in {".rs", ".c", ".h", ".cc", ".cpp", ".hpp", ".sh", ".ps1"}:
            continue
        text = read_text_utf8(path)
        if text is None:
            continue
        rel = path.relative_to(repo_root).as_posix()
        is_shell = ext in {".sh", ".ps1"}
        for line_no, line in enumerate(text.splitlines(), start=1):
            if SAFETY_ALLOW_MARKER in line:
                continue
            for rule_id, pat in HW_FORBIDDEN_COMMON:
                if pat.search(line):
                    errors.append(
                        f"hw-safety: {rel}:{line_no} forbidden hardware pattern ({rule_id})"
                    )
            stripped = line.lstrip()
            if is_shell:
                if not stripped.startswith("#") and ZERO_FLASH_SHELL_RE.search(line):
                    errors.append(
                        f"hw-safety: {rel}:{line_no} forbidden hardware pattern (zero_flash_shell_io)"
                    )
                if not stripped.startswith("#") and WATCHDOG_SHELL_RE.search(line):
                    errors.append(
                        f"hw-safety: {rel}:{line_no} forbidden hardware pattern (watchdog_shell_write)"
                    )
            else:
                if not stripped.startswith(("//", "/*", "*")) and ZERO_FLASH_CODE_RE.search(line):
                    errors.append(
                        f"hw-safety: {rel}:{line_no} forbidden hardware pattern (zero_flash_device_io)"
                    )


# ---------------------------------------------------------------------------
# 5. Zero INV-FW-03 violations across workspace
# ---------------------------------------------------------------------------
win_users_re = re.compile(r"\b[A-Za-z]:\\" + "Users" + r"\\", re.IGNORECASE)
posix_home_re = re.compile(r"(?<![A-Za-z0-9_])/(?:" + "home" + r"|" + "Users" + r")/[A-Za-z0-9._-]+")
aes_key_lit = "aes256" + ".key"
legacy_proj_re = re.compile(r"\b" + "free" + "sp" + r"(?:16)?\b", re.IGNORECASE)
rfc1918_re = re.compile(
    r"\b(?:192\.168\.\d{1,3}\.\d{1,3}|10\.\d{1,3}\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3})\b"
)
priv_key_re = re.compile(r"-----BEGIN\s+(?:[A-Z0-9]+\s+)?PRIVATE\s+KEY-----", re.IGNORECASE)


def is_explicit_docs_comment(rel: str, line: str) -> bool:
    is_doc = rel.startswith("docs/") or rel.endswith(".md")
    if not is_doc:
        return False
    stripped = line.strip()
    return stripped.startswith("<!--") or "doc-comment-example" in stripped


for path in iter_repo_files(repo_root):
    if path.suffix.lower() not in TEXT_EXTENSIONS and path.name not in {"Dockerfile", "Makefile"}:
        continue
    text = read_text_utf8(path)
    if text is None:
        continue
    rel = path.relative_to(repo_root).as_posix()
    for line_no, line in enumerate(text.splitlines(), start=1):
        if win_users_re.search(line):
            errors.append(f"INV-FW-03: {rel}:{line_no} Windows user host path leak")
        if posix_home_re.search(line):
            errors.append(f"INV-FW-03: {rel}:{line_no} POSIX user home host path leak")
        if aes_key_lit in line.lower() or priv_key_re.search(line):
            errors.append(f"INV-FW-03: {rel}:{line_no} cryptographic key material/filename leak")
        if legacy_proj_re.search(line) and rel != ".agents/rules/sp16-ecosystem-naming.md":
            errors.append(f"INV-FW-03: {rel}:{line_no} deprecated legacy project name reference")
        if rfc1918_re.search(line) and not is_explicit_docs_comment(rel, line):
            errors.append(f"INV-FW-03: {rel}:{line_no} RFC 1918 private IP literal")


if errors:
    for err in errors:
        print(f"FAIL: {err}", file=sys.stderr)
    print(f"check-hygiene: FAILED with {len(errors)} violation(s)", file=sys.stderr)
    sys.exit(1)

print("check-hygiene: PASS (LF, rules CSV, no_std, SP-16 ZERO-FLASH/H-05 hardware safety, INV-FW-03 clean)")
PY

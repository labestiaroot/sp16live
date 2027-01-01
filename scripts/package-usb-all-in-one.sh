#!/usr/bin/env bash
# Plug-and-play ALL-IN-ONE FAT32 USB packager for SP16:LIVE v3 (TORAIZ SP-16, Linux 6.12 LTS).
# Assembles a complete USB-root archive containing:
#   - /autoexec.bin (upstream community Boot Menu v1.3.0, dynamically resolved & SHA-256 verified)
#   - /apps/live-kernel/ (Mainline Linux 6.12 LTS zImage-sp16-dtb, DTB, kexec_ram.ko, launch-kernel.sh, app.ini, SHA256SUMS.txt)
#   - /apps/sp16live/ (self-contained BOOT-CONTRACT v0.2 armhf bundle verified under qemu-arm)
#   - /sp16live/{projects,samples,config}/.keep, /Plugins/.keep, and bilingual /README-USB.txt
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
PACKAGE_BUNDLE="${REPO_ROOT}/scripts/package-bundle.sh"

BINARY_PATH=""
OUT_DIR=""
ARCHIVE_NAME="sp16live-usb-all-in-one-armhf"
DEVACCESS_PUBKEY=""
REQUIRE_DRI=0

NEWKERNEL_REPO="labestiaroot/newkernel"
NEWKERNEL_REF="${NEWKERNEL_REF:-68b522f}"
BOOTMENU_FORK_REPO="labestiaroot/bootmenu"

WORK_TMP=""
cleanup_tmp() {
  if [ -n "${WORK_TMP}" ] && [ -d "${WORK_TMP}" ]; then
    rm -rf "${WORK_TMP}"
  fi
}
trap cleanup_tmp EXIT

usage() {
  cat <<'EOF'
Usage:
  scripts/package-usb-all-in-one.sh <sp16live-armhf-elf> <output-dir> [--archive-name <base>] [--with-devaccess <pubkey_file>] [--require-dri]

Options:
  --archive-name <base>     Output ZIP basename without .zip (default: sp16live-usb-all-in-one-armhf)
  --require-dri             Require Mesa etnaviv_dri.so in the bundled sysroot (forwarded to
                            package-bundle.sh). Disabled by default: SP16:LIVE v3 runs on DRM
                            dumb-buffer/GC320 (hw_gles2_ready=false) and CI runners without
                            libgl1-mesa-dri:armhf cannot satisfy it.
  --with-devaccess <file>   Stage SSH dev access using <file> (OpenSSH public key). Copies
                            devaccess.conf.example -> devaccess.conf (ssh=1, http=1,
                            http_port=8080, telnet=0) and stages ssh/authorized_keys (0600).
  NEWKERNEL_REF             Pinned newkernel ref used for launch-kernel.sh/app.ini
                            (default: 68b522f; override via env NEWKERNEL_REF).
  -h, --help                Show this help text
EOF
}

die() {
  echo "package-usb-all-in-one: ERROR: $*" >&2
  exit 1
}

POSITIONAL=()
while [ "$#" -gt 0 ]; do
  case "$1" in
    --archive-name)
      [ "$#" -ge 2 ] || { echo "package-usb-all-in-one: missing value for $1" >&2; exit 2; }
      ARCHIVE_NAME="$2"
      shift 2
      ;;
    --with-devaccess)
      [ "$#" -ge 2 ] || { echo "package-usb-all-in-one: missing value for $1" >&2; exit 2; }
      DEVACCESS_PUBKEY="$2"
      shift 2
      ;;
    --require-dri)
      REQUIRE_DRI=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      while [ "$#" -gt 0 ]; do
        POSITIONAL+=("$1")
        shift
      done
      ;;
    -*)
      echo "package-usb-all-in-one: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      POSITIONAL+=("$1")
      shift
      ;;
  esac
done

if [ "${#POSITIONAL[@]}" -ne 2 ]; then
  echo "package-usb-all-in-one: expected <sp16live-armhf-elf> and <output-dir>" >&2
  usage >&2
  exit 2
fi

BINARY_PATH="${POSITIONAL[0]}"
OUT_DIR="${POSITIONAL[1]}"

[ -f "${BINARY_PATH}" ] || die "release ELF not found: ${BINARY_PATH}"
[ -x "${PACKAGE_BUNDLE}" ] || die "missing packager script: ${PACKAGE_BUNDLE}"

if [ -n "${DEVACCESS_PUBKEY}" ]; then
  [ -f "${DEVACCESS_PUBKEY}" ] || die "--with-devaccess public key file not found: ${DEVACCESS_PUBKEY}"
  [ -s "${DEVACCESS_PUBKEY}" ] || die "--with-devaccess public key file is empty: ${DEVACCESS_PUBKEY}"
  if grep -q 'PRIVATE KEY' "${DEVACCESS_PUBKEY}"; then
    die "--with-devaccess refuses private key material: ${DEVACCESS_PUBKEY}"
  fi
  FIRST_LINE="$(head -n 1 "${DEVACCESS_PUBKEY}")"
  case "${FIRST_LINE}" in
    "ssh-ed25519 "*|"ssh-rsa "*|"ecdsa-sha2-"*) ;;
    *)
      die "--with-devaccess invalid OpenSSH public key prefix in ${DEVACCESS_PUBKEY} (expected ssh-ed25519/ssh-rsa/ecdsa-sha2-)"
      ;;
  esac
fi

[ -n "${ARCHIVE_NAME}" ] || die "--archive-name must not be empty"
case "${ARCHIVE_NAME}" in
  */*|*..*)
    die "invalid --archive-name: ${ARCHIVE_NAME}"
    ;;
esac

for req_cmd in curl jq python3 sha256sum unzip; do
  command -v "${req_cmd}" >/dev/null 2>&1 || die "required command not found in PATH: ${req_cmd}"
done

CURL_OPTS=(--connect-timeout 15 --max-time 180 --retry 3 --retry-delay 2)

# Query GitHub REST API via gh CLI when available, falling back to curl (authenticated if token set).
github_api_json() {
  local endpoint="$1"
  if command -v gh >/dev/null 2>&1; then
    local out
    if out="$(gh api "${endpoint}" 2>/dev/null)"; then
      printf '%s\n' "${out}"
      return 0
    fi
  fi
  local token="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
  if [ -n "${token}" ]; then
    curl -fsSL "${CURL_OPTS[@]}" \
      -H "Accept: application/vnd.github+json" \
      -H "Authorization: Bearer ${token}" \
      "https://api.github.com/${endpoint}"
  else
    curl -fsSL "${CURL_OPTS[@]}" \
      -H "Accept: application/vnd.github+json" \
      "https://api.github.com/${endpoint}"
  fi
}

# Resolve the newest successful main-branch ci.yml run ID containing a given non-expired artifact.
find_newkernel_artifact_run_id() {
  local artifact_name="$1"
  local artifacts_json direct_run_id
  if artifacts_json="$(github_api_json "repos/${NEWKERNEL_REPO}/actions/artifacts?name=${artifact_name}&per_page=100" 2>/dev/null)"; then
    direct_run_id="$(printf '%s\n' "${artifacts_json}" \
      | jq -r '.artifacts[] | select(.expired == false and .workflow_run.head_branch == "main") | .workflow_run.id' \
      | head -n 1)"
    if [ -n "${direct_run_id}" ]; then
      printf '%s\n' "${direct_run_id}"
      return 0
    fi
  fi
  local runs_json
  if ! runs_json="$(github_api_json "repos/${NEWKERNEL_REPO}/actions/workflows/ci.yml/runs?branch=main&status=success&per_page=20" 2>/dev/null)"; then
    return 1
  fi
  local run_id
  while IFS= read -r run_id; do
    [ -n "${run_id}" ] || continue
    local arts_json found_id
    if arts_json="$(github_api_json "repos/${NEWKERNEL_REPO}/actions/runs/${run_id}/artifacts" 2>/dev/null)"; then
      found_id="$(printf '%s\n' "${arts_json}" \
        | jq -r --arg name "${artifact_name}" '.artifacts[] | select(.name == $name and .expired == false) | .id' \
        | head -n 1)"
      if [ -n "${found_id}" ]; then
        printf '%s\n' "${run_id}"
        return 0
      fi
    fi
  done < <(printf '%s\n' "${runs_json}" | jq -r '.workflow_runs[].id')
  return 1
}

validate_safe_zip_members() {
  local archive_path="$1"
  local dest_root="$2"
  python3 - "${archive_path}" "${dest_root}" <<'PY'
from __future__ import annotations

import pathlib
import stat
import sys
import zipfile

archive_path = pathlib.Path(sys.argv[1])
dest_root = pathlib.Path(sys.argv[2]).resolve()


def validate_member_path(member_name: str) -> pathlib.Path:
    if "\x00" in member_name:
        raise SystemExit(f"package-usb-all-in-one: refused NUL byte in archive member: {member_name!r}")
    norm = member_name.replace("\\", "/")
    if norm.startswith("/") or (len(norm) >= 2 and norm[1] == ":"):
        raise SystemExit(f"package-usb-all-in-one: refused absolute archive member path: {member_name}")
    parts = [p for p in norm.split("/") if p not in ("", ".")]
    if any(p == ".." for p in parts):
        raise SystemExit(f"package-usb-all-in-one: refused traversal archive member path: {member_name}")
    target = (dest_root / pathlib.Path(*parts)).resolve() if parts else dest_root
    if target != dest_root and dest_root not in target.parents:
        raise SystemExit(f"package-usb-all-in-one: refused archive member escaping extraction root: {member_name}")
    return target


with zipfile.ZipFile(archive_path, "r") as zf:
    for info in zf.infolist():
        mode = (info.external_attr >> 16) & 0xFFFF
        if stat.S_ISLNK(mode):
            raise SystemExit(f"package-usb-all-in-one: refused symlink in zip archive: {info.filename}")
        validate_member_path(info.filename)
PY
}

validate_gh_download_tree() {
  local dest_dir="$1"
  local artifact_name="$2"

  local symlink_out find_rc=0
  symlink_out="$(find "${dest_dir}" -type l -print -quit)" || find_rc=$?
  if [ "${find_rc}" -ne 0 ]; then
    die "failed to scan downloaded artifact ${artifact_name} for symlinks (find exited ${find_rc})"
  fi
  if [ -n "${symlink_out}" ]; then
    die "refused symlink in downloaded artifact ${artifact_name}: ${symlink_out}"
  fi

  local dest_root="${dest_dir%/}"
  local listing="${WORK_TMP}/gh-download-scan-${artifact_name}.find"
  rm -f "${listing}"
  local scan_rc=0
  find "${dest_dir}" -mindepth 1 -print0 > "${listing}" || scan_rc=$?
  if [ "${scan_rc}" -ne 0 ]; then
    rm -f "${listing}"
    die "failed to scan downloaded artifact ${artifact_name} for unsafe paths (find exited ${scan_rc})"
  fi
  local path rel
  while IFS= read -r -d '' path; do
    rel="${path#"${dest_root}"/}"
    case "${rel}" in
      ""|/*|../*|*/../*|*/..|*\\*)
        rm -f "${listing}"
        die "refused unsafe path in downloaded artifact ${artifact_name}: ${path}"
        ;;
    esac
  done < "${listing}"
  rm -f "${listing}"
}

download_newkernel_artifact() {
  local artifact_name="$1"
  local dest_dir="$2"
  local run_id=""

  mkdir -p "${dest_dir}"
  run_id="$(find_newkernel_artifact_run_id "${artifact_name}" || true)"

  if [ "${SP16LIVE_SKIP_GH_DOWNLOAD:-0}" != "1" ] && [ -n "${run_id}" ] && command -v gh >/dev/null 2>&1; then
    echo "package-usb-all-in-one: downloading ${artifact_name} (run ${run_id}) from ${NEWKERNEL_REPO} via gh..."
    if gh run download "${run_id}" -R "${NEWKERNEL_REPO}" -n "${artifact_name}" -D "${dest_dir}" >/dev/null 2>&1; then
      validate_gh_download_tree "${dest_dir}" "${artifact_name}"
      return 0
    fi
    echo "package-usb-all-in-one: gh run download unavailable for ${artifact_name}; falling back to nightly.link..." >&2
  fi

  local zip_tmp="${WORK_TMP}/${artifact_name}.zip"
  local urls=()
  if [ -n "${run_id}" ]; then
    urls+=("https://nightly.link/${NEWKERNEL_REPO}/actions/runs/${run_id}/${artifact_name}.zip")
  fi
  urls+=(
    "https://nightly.link/${NEWKERNEL_REPO}/workflows/ci/main/${artifact_name}.zip"
    "https://nightly.link/${NEWKERNEL_REPO}/workflows/ci.yml/main/${artifact_name}.zip"
  )

  local url
  for url in "${urls[@]}"; do
    rm -f "${zip_tmp}"
    echo "package-usb-all-in-one: downloading ${url}..."
    if curl -fsSL "${CURL_OPTS[@]}" -o "${zip_tmp}" "${url}" \
      && unzip -tqq "${zip_tmp}" >/dev/null 2>&1 \
      && validate_safe_zip_members "${zip_tmp}" "${dest_dir}"; then
      unzip -q -o "${zip_tmp}" -d "${dest_dir}"
      return 0
    fi
  done

  die "failed to download ${artifact_name} from ${NEWKERNEL_REPO} (gh and nightly.link fallbacks exhausted)"
}

# Determine deterministic timestamp for reproducible ZIP output.
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
  EPOCH="${SOURCE_DATE_EPOCH}"
elif command -v git >/dev/null 2>&1 && git -C "${REPO_ROOT}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  EPOCH="$(git -C "${REPO_ROOT}" log -1 --format=%ct 2>/dev/null || echo 0)"
else
  EPOCH="0"
fi

WORK_TMP="$(mktemp -d "${TMPDIR:-/tmp}/sp16live-usb-aio.XXXXXX")"
mkdir -p "${OUT_DIR}"
OUT_DIR_ABS="$(cd "${OUT_DIR}" && pwd -P)"
USB_ROOT="${OUT_DIR_ABS}/usb-root"

rm -rf "${USB_ROOT}"
mkdir -p \
  "${USB_ROOT}/apps/live-kernel" \
  "${USB_ROOT}/apps/sp16live" \
  "${USB_ROOT}/sp16live/projects" \
  "${USB_ROOT}/sp16live/samples" \
  "${USB_ROOT}/sp16live/config" \
  "${USB_ROOT}/Plugins"

# ---------------------------------------------------------------------------
# A. Community Boot Menu (/autoexec.bin) — resolved dynamically via fork parent
# ---------------------------------------------------------------------------
echo "package-usb-all-in-one: resolving upstream community Boot Menu release..."
BOOTMENU_META="$(github_api_json "repos/${BOOTMENU_FORK_REPO}")"
BOOTMENU_UPSTREAM="$(printf '%s\n' "${BOOTMENU_META}" | jq -r '.parent.full_name // empty')"
if [ -z "${BOOTMENU_UPSTREAM}" ] || ! printf '%s' "${BOOTMENU_UPSTREAM}" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$'; then
  die "failed to resolve valid upstream Boot Menu repository from ${BOOTMENU_FORK_REPO}"
fi

BOOTMENU_REL="$(github_api_json "repos/${BOOTMENU_UPSTREAM}/releases/latest")"
BOOTMENU_TAG="$(printf '%s\n' "${BOOTMENU_REL}" | jq -r '.tag_name // empty')"
AUTOEXEC_URL="$(printf '%s\n' "${BOOTMENU_REL}" | jq -r '.assets[] | select(.name == "autoexec.bin") | .browser_download_url' | head -n 1)"
AUTOEXEC_SUMS_URL="$(printf '%s\n' "${BOOTMENU_REL}" | jq -r '.assets[] | select(.name == "SHA256SUMS") | .browser_download_url' | head -n 1)"

[ -n "${AUTOEXEC_URL}" ] || die "upstream Boot Menu release (${BOOTMENU_TAG}) missing autoexec.bin asset"
[ -n "${AUTOEXEC_SUMS_URL}" ] || die "upstream Boot Menu release (${BOOTMENU_TAG}) missing SHA256SUMS asset"

BOOTMENU_DL="${WORK_TMP}/bootmenu"
mkdir -p "${BOOTMENU_DL}"
curl -fsSL "${CURL_OPTS[@]}" -o "${BOOTMENU_DL}/autoexec.bin" "${AUTOEXEC_URL}"
curl -fsSL "${CURL_OPTS[@]}" -o "${BOOTMENU_DL}/SHA256SUMS" "${AUTOEXEC_SUMS_URL}"

EXPECTED_AUTOEXEC_SHA="$(awk '
  {
    sub(/\r$/, "", $0)
    if ($0 ~ /^[ \t]*$/ || $0 ~ /^[ \t]*#/) next
    f = $2
    sub(/^\*/, "", f)
    sub(/^\.\//, "", f)
    if (f == "autoexec.bin") {
      print tolower($1)
      exit 0
    }
  }
' "${BOOTMENU_DL}/SHA256SUMS")"

if ! printf '%s' "${EXPECTED_AUTOEXEC_SHA}" | grep -Eq '^[0-9a-f]{64}$'; then
  die "invalid or missing autoexec.bin digest in upstream Boot Menu SHA256SUMS"
fi

ACTUAL_AUTOEXEC_SHA="$(sha256sum "${BOOTMENU_DL}/autoexec.bin" | awk '{print tolower($1)}')"
if [ "${ACTUAL_AUTOEXEC_SHA}" != "${EXPECTED_AUTOEXEC_SHA}" ]; then
  die "autoexec.bin SHA-256 mismatch (expected=${EXPECTED_AUTOEXEC_SHA}, actual=${ACTUAL_AUTOEXEC_SHA})"
fi

install -m 0644 "${BOOTMENU_DL}/autoexec.bin" "${USB_ROOT}/autoexec.bin"
echo "package-usb-all-in-one: verified community Boot Menu ${BOOTMENU_TAG} autoexec.bin (sha256=${ACTUAL_AUTOEXEC_SHA})"

# ---------------------------------------------------------------------------
# B. Mainline Linux 6.12 Kernel (apps/live-kernel/)
# ---------------------------------------------------------------------------
LK_STAGE="${WORK_TMP}/live-kernel"
mkdir -p "${LK_STAGE}/stage1" "${LK_STAGE}/stage3"

curl -fsSL "${CURL_OPTS[@]}" -o "${LK_STAGE}/launch-kernel.sh" \
  "https://raw.githubusercontent.com/${NEWKERNEL_REPO}/${NEWKERNEL_REF}/bootmenu-app/launch-kernel.sh"
curl -fsSL "${CURL_OPTS[@]}" -o "${LK_STAGE}/app.ini" \
  "https://raw.githubusercontent.com/${NEWKERNEL_REPO}/${NEWKERNEL_REF}/bootmenu-app/app.ini"

for lk_text in "${LK_STAGE}/launch-kernel.sh" "${LK_STAGE}/app.ini"; do
  if LC_ALL=C grep -q $'\r' "${lk_text}"; then
    die "CR/CRLF detected in downloaded ${lk_text}"
  fi
done

download_newkernel_artifact "stage1-kexec-ram-ko" "${LK_STAGE}/stage1"
download_newkernel_artifact "stage3-mainline-6-12-zimage-dtb" "${LK_STAGE}/stage3"

KEXEC_KO="$(find "${LK_STAGE}/stage1" -type f -name 'kexec_ram.ko' | head -n 1 || true)"
ZIMAGE_DTB="$(find "${LK_STAGE}/stage3" -type f -name 'zImage-sp16-dtb' | head -n 1 || true)"
SP16_DTB="$(find "${LK_STAGE}/stage3" -type f -name 'imx6q-toraiz-sp16.dtb' | head -n 1 || true)"

if [ -z "${KEXEC_KO}" ] || [ ! -f "${KEXEC_KO}" ]; then
  die "kexec_ram.ko missing from stage1-kexec-ram-ko artifact"
fi
if [ -z "${ZIMAGE_DTB}" ] || [ ! -f "${ZIMAGE_DTB}" ]; then
  die "zImage-sp16-dtb missing from stage3-mainline-6-12-zimage-dtb artifact"
fi
if [ -z "${SP16_DTB}" ] || [ ! -f "${SP16_DTB}" ]; then
  die "imx6q-toraiz-sp16.dtb missing from stage3-mainline-6-12-zimage-dtb artifact"
fi

# Fail-closed binary verification of kexec_ram.ko, zImage-sp16-dtb, and imx6q-toraiz-sp16.dtb.
python3 - "${KEXEC_KO}" "${ZIMAGE_DTB}" "${SP16_DTB}" <<'PY'
from __future__ import annotations

import pathlib
import struct
import sys

kexec_ko_path = pathlib.Path(sys.argv[1])
zimage_path = pathlib.Path(sys.argv[2])
dtb_path = pathlib.Path(sys.argv[3])

ko_bytes = kexec_ko_path.read_bytes()
if len(ko_bytes) < 64 or ko_bytes[:4] != b"\x7fELF":
    raise SystemExit("package-usb-all-in-one: kexec_ram.ko is not a valid ELF module")
for required_sym in (b"ubi_devices", b"atags_addr"):
    if required_sym not in ko_bytes:
        raise SystemExit(
            f"package-usb-all-in-one: kexec_ram.ko missing required parameter symbol: {required_sym.decode()}"
        )

zimage_bytes = zimage_path.read_bytes()
max_zimage_bytes = 16 * 1024 * 1024
if len(zimage_bytes) < 4096 or len(zimage_bytes) > max_zimage_bytes:
    raise SystemExit(
        f"package-usb-all-in-one: zImage-sp16-dtb size out of bounds ({len(zimage_bytes)} bytes, max {max_zimage_bytes})"
    )
(zimage_magic,) = struct.unpack_from("<I", zimage_bytes, 36)
if zimage_magic != 0x016F2818:
    raise SystemExit(
        f"package-usb-all-in-one: zImage-sp16-dtb bad ARM zImage magic at offset 36: 0x{zimage_magic:08x} (expected 0x016f2818)"
    )
if b"pioneer,toraiz-sp16" not in zimage_bytes:
    raise SystemExit("package-usb-all-in-one: zImage-sp16-dtb does not embed pioneer,toraiz-sp16 DTB")

dtb_bytes = dtb_path.read_bytes()
if len(dtb_bytes) < 40 or struct.unpack_from(">I", dtb_bytes, 0)[0] != 0xD00DFEED:
    raise SystemExit("package-usb-all-in-one: imx6q-toraiz-sp16.dtb is not a valid FDT blob")
if b"pioneer,toraiz-sp16" not in dtb_bytes:
    raise SystemExit("package-usb-all-in-one: imx6q-toraiz-sp16.dtb missing pioneer,toraiz-sp16 compatible")
PY

LK_OUT="${USB_ROOT}/apps/live-kernel"
install -m 0644 "${KEXEC_KO}" "${LK_OUT}/kexec_ram.ko"
install -m 0644 "${ZIMAGE_DTB}" "${LK_OUT}/zImage-sp16-dtb"
install -m 0644 "${SP16_DTB}" "${LK_OUT}/imx6q-toraiz-sp16.dtb"
install -m 0755 "${LK_STAGE}/launch-kernel.sh" "${LK_OUT}/launch-kernel.sh"
install -m 0644 "${LK_STAGE}/app.ini" "${LK_OUT}/app.ini"

(
  cd "${LK_OUT}"
  sha256sum \
    kexec_ram.ko \
    zImage-sp16-dtb \
    imx6q-toraiz-sp16.dtb \
    launch-kernel.sh \
    app.ini \
    | awk '{print tolower($1) "  " $2}' > SHA256SUMS.txt
  sha256sum -c SHA256SUMS.txt >/dev/null
)
chmod 0644 "${LK_OUT}/SHA256SUMS.txt"
echo "package-usb-all-in-one: verified apps/live-kernel/ payloads and SHA256SUMS.txt"

# ---------------------------------------------------------------------------
# C. Self-Contained apps/sp16live/ (BOOT-CONTRACT v0.2, QEMU armhf verified)
# ---------------------------------------------------------------------------
SP16_STAGE="${WORK_TMP}/sp16live-stage"
BUNDLE_ARGS=(--auto-sysroot --verify-qemu)
if [ "${REQUIRE_DRI}" -eq 1 ]; then
  BUNDLE_ARGS+=(--require-dri)
fi
bash "${PACKAGE_BUNDLE}" "${BINARY_PATH}" "${SP16_STAGE}" "${BUNDLE_ARGS[@]}"

rm -rf "${USB_ROOT}/apps/sp16live"
cp -a "${SP16_STAGE}/apps/sp16live" "${USB_ROOT}/apps/sp16live"
(
  cd "${USB_ROOT}/apps/sp16live"
  sha256sum -c SHA256SUMS.txt >/dev/null
)

# ---------------------------------------------------------------------------
# C2. Optional developer access staging (--with-devaccess)
# ---------------------------------------------------------------------------
if [ -n "${DEVACCESS_PUBKEY}" ]; then
  DEVACCESS_SRC="${REPO_ROOT}/packaging/sp16live-bundle/devaccess.conf.example"
  [ -f "${DEVACCESS_SRC}" ] || die "missing devaccess template: ${DEVACCESS_SRC}"
  install -m 0644 "${DEVACCESS_SRC}" "${USB_ROOT}/devaccess.conf"
  install -m 0644 "${DEVACCESS_SRC}" "${USB_ROOT}/apps/sp16live/devaccess.conf"
  mkdir -p "${USB_ROOT}/ssh"
  install -m 0600 "${DEVACCESS_PUBKEY}" "${USB_ROOT}/ssh/authorized_keys"
  # D-05: Regenerate deterministic sorted SHA256SUMS.txt AFTER adding
  # devaccess.conf so stage-sp16-usb.sh / sha256sum -c verify it too.
  DEVACCESS_SUMS_TMP="$(mktemp)"
  (
    cd "${USB_ROOT}/apps/sp16live"
    find . -type f ! -name SHA256SUMS.txt -print0 \
      | LC_ALL=C sort -z \
      | while IFS= read -r -d '' rel_path; do
          clean_path="${rel_path#./}"
          sha256sum "${clean_path}"
        done > "${DEVACCESS_SUMS_TMP}"
  )
  mv -f "${DEVACCESS_SUMS_TMP}" "${USB_ROOT}/apps/sp16live/SHA256SUMS.txt"
  chmod 0644 "${USB_ROOT}/apps/sp16live/SHA256SUMS.txt"
  (
    cd "${USB_ROOT}/apps/sp16live"
    grep -q '  devaccess.conf$' SHA256SUMS.txt
    sha256sum -c SHA256SUMS.txt >/dev/null
  )
  echo "package-usb-all-in-one: staged devaccess.conf + ssh/authorized_keys from ${DEVACCESS_PUBKEY} (SHA256SUMS.txt updated)"
fi

# ---------------------------------------------------------------------------
# D. Ready Data Folders & Bilingual README-USB.txt
# ---------------------------------------------------------------------------
: > "${USB_ROOT}/sp16live/projects/.keep"
: > "${USB_ROOT}/sp16live/samples/.keep"
: > "${USB_ROOT}/sp16live/config/.keep"
: > "${USB_ROOT}/Plugins/.keep"

cat > "${USB_ROOT}/README-USB.txt" <<'EOF'
========================================================================
SP16:LIVE v3 — ALL-IN-ONE Plug-and-Play USB Stick (TORAIZ SP-16)
Mainline Linux 6.12 LTS | 100% ZERO-FLASH (RAM-only kernel handoff)
========================================================================

[ESPAÑOL — INICIO RÁPIDO]
1. Formateá un pendrive USB en FAT32 (o borrá los archivos viejos de
   boot/apps del pendrive, haciendo backup previo de tus Projects/ y
   Samples/ si tenés).
2. Descomprimí este archivo ZIP DIRECTAMENTE en la raíz del pendrive
   (deben quedar en la raíz: autoexec.bin, apps/, sp16live/, Plugins/).
3. Expulsá el pendrive de forma segura, enchufalo en el puerto USB
   frontal de la TORAIZ SP-16, encendé el equipo y elegí:
      SP16:LIVE v3
   El sistema arrancará automáticamente el kernel Linux 6.12 LTS en RAM
   y lanzará SP16:LIVE v3 sin tocar jamás la memoria flash interna.
   Para volver al sistema original de Pioneer, apagá la SP-16 y sacá
   el pendrive.

[ENGLISH — QUICK START]
1. Format a USB flash drive as FAT32 (or remove old boot/app files from
   the stick after backing up your existing Projects/ and Samples/).
2. Extract this ZIP archive DIRECTLY onto the root of the USB stick
   (top-level entries must be: autoexec.bin, apps/, sp16live/, Plugins/).
3. Safely eject the USB stick, plug it into your TORAIZ SP-16, power on,
   and select:
      SP16:LIVE v3
   It automatically boots Mainline Linux 6.12 LTS in RAM and launches
   SP16:LIVE v3 without ever modifying internal flash storage.
   To return to stock Pioneer firmware, power off and unplug the USB stick.

[USB LAYOUT]
  /autoexec.bin             Community Boot Menu (stock 3.0.101 entry)
  /apps/live-kernel/        Mainline Linux 6.12 LTS RAM kexec payload
  /apps/sp16live/           Self-contained SP16:LIVE v3 armhf bundle
  /sp16live/projects/       User .sixteen project bundles
  /sp16live/samples/        User WAV samples
  /sp16live/config/         Runtime configuration
  /Plugins/                 ARMv7 hard-float (.clap) plugins

[LEGAL / TRADEMARKS]
  SP16:LIVE is an independent community project with NO affiliation,
  endorsement, or sponsorship from Pioneer DJ, AlphaTheta Corporation,
  or any of their affiliates. Pioneer DJ, TORAIZ, TORAIZ SP-16, and
  PRO DJ LINK are trademarks or registered trademarks of AlphaTheta
  Corporation. Zero-Flash: factory firmware is never modified; Linux
  6.12 LTS boots strictly in volatile RAM.
========================================================================
EOF
chmod 0644 "${USB_ROOT}/README-USB.txt"

# ---------------------------------------------------------------------------
# E. Build Deterministic <output-dir>/<archive-name>.zip + USB_SHA256SUMS.txt
# ---------------------------------------------------------------------------
ZIP_PATH="${OUT_DIR_ABS}/${ARCHIVE_NAME}.zip"
rm -f "${ZIP_PATH}"

python3 - "${USB_ROOT}" "${ZIP_PATH}" "${EPOCH}" <<'PY'
from __future__ import annotations

import datetime
import pathlib
import sys
import zipfile

usb_root = pathlib.Path(sys.argv[1]).resolve()
zip_path = pathlib.Path(sys.argv[2]).resolve()
epoch = int(sys.argv[3])
dt = datetime.datetime.fromtimestamp(max(epoch, 315532800), tz=datetime.timezone.utc)
date_time = (dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second)

with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
    for path in sorted(usb_root.rglob("*")):
        if path.is_symlink():
            raise SystemExit(f"package-usb-all-in-one: refused symlink inside usb-root: {path}")
        if not path.is_file():
            continue
        rel = path.relative_to(usb_root).as_posix()
        info = zipfile.ZipInfo(rel, date_time=date_time)
        info.compress_type = zipfile.ZIP_DEFLATED
        mode = path.stat().st_mode & 0o777
        info.external_attr = mode << 16
        zf.writestr(info, path.read_bytes())
PY

unzip -tqq "${ZIP_PATH}"

(
  cd "${OUT_DIR_ABS}"
  sha256sum "${ARCHIVE_NAME}.zip" | awk '{print tolower($1) "  " $2}' > USB_SHA256SUMS.txt
  sha256sum -c USB_SHA256SUMS.txt >/dev/null
)
chmod 0644 "${OUT_DIR_ABS}/USB_SHA256SUMS.txt"

ZIP_SHA="$(awk '{print $1}' "${OUT_DIR_ABS}/USB_SHA256SUMS.txt")"
echo "package-usb-all-in-one: PASS (${ZIP_PATH}, sha256=${ZIP_SHA})"

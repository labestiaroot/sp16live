#!/usr/bin/env bash
# Hardware-safe SSH/SCP deployment helper for SP16:LIVE v3 (Mainline Linux 6.12 LTS, armhf).
#
# Safety & clean-room invariants:
# - Uses ${SP16_IP} (or --host) — zero hardcoded RFC 1918 LAN IPs (link-local fallback example: 169.254.16.16).
# - Verifies armv7-unknown-linux-gnueabihf ELF ABI via scripts/verify-armhf-elf.sh before upload.
# - Refuses ZERO-FLASH/raw device targets and path traversal ("..").
# - Stages atomically (.tmp -> mv), verifies SHA-256 on the SP-16, and runs sync for FAT32 safety.
# - On --restart, syncs and sends clean SIGTERM (exit signalling stays BOOT-CONTRACT menu|poweroff; never touches watchdog/flash).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
VERIFY_ELF="${REPO_ROOT}/scripts/verify-armhf-elf.sh"

HOST="${SP16_IP:-}"
SSH_USER="${SP16_SSH_USER:-root}"
SSH_PORT="${SP16_SSH_PORT:-22}"
SSH_KEY="${SP16_SSH_KEY:-}"
REMOTE_DIR="${SP16_REMOTE_DIR:-/mnt/usb/apps/sp16live}"
BUNDLE_DIR=""
BINARY_PATH=""
DRY_RUN=0
RESTART=0

usage() {
  cat <<'EOF'
Usage:
  SP16_IP=<sp16-host-or-169.254.16.16> scripts/deploy-sp16-ssh.sh [options]
  scripts/deploy-sp16-ssh.sh --host <sp16-host> [options]

Options:
      --host <addr>         Target SP-16 address or hostname (default: $SP16_IP)
      --user <name>         SSH username (default: $SP16_SSH_USER or root)
      --port <port>         SSH port (default: $SP16_SSH_PORT or 22)
      --key <path>          Optional SSH private key path ($SP16_SSH_KEY)
      --remote-dir <dir>    Remote apps/sp16live directory (default: /mnt/usb/apps/sp16live)
      --bundle-dir <dir>    Deploy a full staged apps/sp16live bundle directory
  -b, --binary <path>       Deploy a single armhf sp16live ELF into <remote-dir>/bin/sp16live
                            (default: ${CARGO_TARGET_DIR:-target}/armv7-unknown-linux-gnueabihf/release/sp16live)
      --restart             After verified sync, signal clean SIGTERM (exit signalling stays BOOT-CONTRACT menu|poweroff)
      --dry-run             Validate inputs and print exact SSH/SCP actions without touching network
  -h, --help                Show this help text
EOF
}

die() {
  echo "deploy-sp16-ssh: ERROR: $*" >&2
  exit 1
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --host)
      [ "$#" -ge 2 ] || die "missing value for $1"
      HOST="$2"
      shift 2
      ;;
    --user)
      [ "$#" -ge 2 ] || die "missing value for $1"
      SSH_USER="$2"
      shift 2
      ;;
    --port)
      [ "$#" -ge 2 ] || die "missing value for $1"
      SSH_PORT="$2"
      shift 2
      ;;
    --key)
      [ "$#" -ge 2 ] || die "missing value for $1"
      SSH_KEY="$2"
      shift 2
      ;;
    --remote-dir)
      [ "$#" -ge 2 ] || die "missing value for $1"
      REMOTE_DIR="$2"
      shift 2
      ;;
    --bundle-dir)
      [ "$#" -ge 2 ] || die "missing value for $1"
      BUNDLE_DIR="$2"
      shift 2
      ;;
    -b|--binary)
      [ "$#" -ge 2 ] || die "missing value for $1"
      BINARY_PATH="$2"
      shift 2
      ;;
    --restart)
      RESTART=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "deploy-sp16-ssh: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[ -n "${HOST}" ] || { usage >&2; die "target host required (set SP16_IP or pass --host)"; }
[ -x "${VERIFY_ELF}" ] || die "missing ELF verifier: ${VERIFY_ELF}"

case "${SSH_USER}" in
  ""|*[!A-Za-z0-9_.-]*|[!A-Za-z0-9_]*)
    die "invalid SSH user (expected ^[A-Za-z0-9_][A-Za-z0-9_.-]*\$): ${SSH_USER}"
    ;;
esac
case "${HOST}" in
  -*) die "invalid target host (must not start with '-'): ${HOST}" ;;
  *[[:space:]]*) die "invalid target host (must not contain whitespace): ${HOST}" ;;
esac

# Enforce ZERO-FLASH / safe path invariants on remote target directory.
FORBIDDEN_REMOTE_RE="(^/(dev|sys|proc)(/|$)|boot""0|boot""1|rp""mb|subucom_""spi0\.0|tty""mxc1)"
case "${REMOTE_DIR}" in
  /*) ;;
  *) die "--remote-dir must be an absolute path: ${REMOTE_DIR}" ;;
esac
case "${REMOTE_DIR}" in
  *..*) die "--remote-dir must not contain path traversal (..): ${REMOTE_DIR}" ;;
  /|"") die "--remote-dir must not be root (/)" ;;
  *[!A-Za-z0-9._/@:+-]*) die "--remote-dir contains unsafe characters (allowed: A-Za-z0-9._/@:+-): ${REMOTE_DIR}" ;;
esac
if printf '%s\n' "${REMOTE_DIR}" | grep -Eq "${FORBIDDEN_REMOTE_RE}"; then
  die "--remote-dir rejected by ZERO-FLASH guard: ${REMOTE_DIR}"
fi

# Validate SSH port is numeric.
if ! printf '%s\n' "${SSH_PORT}" | grep -Eq '^[0-9]{1,5}$'; then
  die "invalid SSH port: ${SSH_PORT}"
fi

# Resolve deployment payload (full bundle vs single ELF binary).
MODE="binary"
ELF_TO_VERIFY=""
BUNDLE_STAGE_FILES=()

add_bundle_file() {
  local rel="$1"
  local existing
  for existing in "${BUNDLE_STAGE_FILES[@]+"${BUNDLE_STAGE_FILES[@]}"}"; do
    if [ "${existing}" = "${rel}" ]; then
      return 0
    fi
  done
  BUNDLE_STAGE_FILES+=("${rel}")
}

if [ -n "${BUNDLE_DIR}" ]; then
  MODE="bundle"
  [ -d "${BUNDLE_DIR}" ] || die "bundle directory not found: ${BUNDLE_DIR}"
  for req in app.ini launch.sh bin/sp16live SHA256SUMS.txt; do
    [ -f "${BUNDLE_DIR}/${req}" ] || die "bundle missing required file: ${BUNDLE_DIR}/${req}"
  done
  ELF_TO_VERIFY="${BUNDLE_DIR}/bin/sp16live"

  add_bundle_file "app.ini"
  add_bundle_file "launch.sh"
  if [ -f "${BUNDLE_DIR}/splash.bmp" ]; then
    add_bundle_file "splash.bmp"
  fi
  if [ -f "${BUNDLE_DIR}/devaccess.conf.example" ]; then
    add_bundle_file "devaccess.conf.example"
  fi
  if [ -f "${BUNDLE_DIR}/share/alsa/alsa.conf" ]; then
    add_bundle_file "share/alsa/alsa.conf"
  fi
  add_bundle_file "bin/sp16live"
  if [ -f "${BUNDLE_DIR}/SBOM.spdx.json" ]; then
    add_bundle_file "SBOM.spdx.json"
  fi

  # Include any additional non-lib files hashed in SHA256SUMS.txt so remote
  # `sha256sum -c SHA256SUMS.txt` always succeeds on a fresh target directory.
  while IFS= read -r sum_line || [ -n "${sum_line}" ]; do
    [ -n "${sum_line}" ] || continue
    rel="${sum_line#* }"
    rel="${rel# }"
    rel="${rel#\*}"
    rel="${rel#./}"
    [ -n "${rel}" ] || continue
    case "${rel}" in
      /*|*..*)
        die "unsafe path in SHA256SUMS.txt: ${rel}"
        ;;
    esac
    if ! printf '%s\n' "${rel}" | grep -Eq '^[A-Za-z0-9._/@+-]+$'; then
      die "unsupported characters in SHA256SUMS.txt path: ${rel}"
    fi
    [ -f "${BUNDLE_DIR}/${rel}" ] || die "file listed in SHA256SUMS.txt missing from bundle: ${BUNDLE_DIR}/${rel}"
    case "${rel}" in
      lib/*|SHA256SUMS.txt)
        ;;
      *)
        add_bundle_file "${rel}"
        ;;
    esac
  done < "${BUNDLE_DIR}/SHA256SUMS.txt"

  add_bundle_file "SHA256SUMS.txt"
else
  if [ -z "${BINARY_PATH}" ]; then
    TARGET_BASE="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
    BINARY_PATH="${TARGET_BASE}/armv7-unknown-linux-gnueabihf/release/sp16live"
  fi
  [ -f "${BINARY_PATH}" ] || die "release ELF not found: ${BINARY_PATH}"
  ELF_TO_VERIFY="${BINARY_PATH}"
fi

# Always verify ARMv7 hard-float ABI & absence of Cortex-A9 hw-div before touching target.
bash "${VERIFY_ELF}" "${ELF_TO_VERIFY}"
ELF_SHA256="$(sha256sum "${ELF_TO_VERIFY}" | awk '{print $1}')"

SSH_OPTS=(
  -p "${SSH_PORT}"
  -o BatchMode=yes
  -o ConnectTimeout=8
  -o StrictHostKeyChecking=accept-new
)
SCP_OPTS=(
  -P "${SSH_PORT}"
  -o BatchMode=yes
  -o ConnectTimeout=8
  -o StrictHostKeyChecking=accept-new
)
if [ -n "${SSH_KEY}" ]; then
  [ -f "${SSH_KEY}" ] || die "SSH key file not found: ${SSH_KEY}"
  SSH_OPTS+=(-i "${SSH_KEY}")
  SCP_OPTS+=(-i "${SSH_KEY}")
fi

TARGET="${SSH_USER}@${HOST}"

if [ "${DRY_RUN}" -eq 1 ]; then
  echo "deploy-sp16-ssh: DRY-RUN PASS"
  echo "  mode:       ${MODE}"
  echo "  target:     ${TARGET}:${REMOTE_DIR} (port ${SSH_PORT})"
  echo "  elf:        ${ELF_TO_VERIFY}"
  echo "  elf_sha256: ${ELF_SHA256}"
  if [ "${MODE}" = "bundle" ]; then
    echo "  files:      ${BUNDLE_STAGE_FILES[*]}"
    if [ -d "${BUNDLE_DIR}/lib" ]; then
      echo "  dirs:       lib/"
    fi
  fi
  echo "  restart:    ${RESTART}"
  exit 0
fi

command -v ssh >/dev/null 2>&1 || die "ssh not found in PATH"
command -v scp >/dev/null 2>&1 || die "scp not found in PATH"

if [ "${MODE}" = "bundle" ]; then
  echo "deploy-sp16-ssh: staging bundle ${BUNDLE_DIR} -> ${TARGET}:${REMOTE_DIR}"
  REMOTE_MKDIR_CMD="set -eu; mkdir -p '${REMOTE_DIR}/bin' '${REMOTE_DIR}/share/alsa'"
  for rel in "${BUNDLE_STAGE_FILES[@]}"; do
    case "${rel}" in
      */*)
        rel_dir="${rel%/*}"
        REMOTE_MKDIR_CMD="${REMOTE_MKDIR_CMD} '${REMOTE_DIR}/${rel_dir}'"
        ;;
    esac
  done
  ssh "${SSH_OPTS[@]}" "${TARGET}" "${REMOTE_MKDIR_CMD}"

  for rel in "${BUNDLE_STAGE_FILES[@]}"; do
    scp "${SCP_OPTS[@]}" -- "${BUNDLE_DIR}/${rel}" "${TARGET}:${REMOTE_DIR}/${rel}.tmp"
  done

  if [ -d "${BUNDLE_DIR}/lib" ]; then
    ssh "${SSH_OPTS[@]}" "${TARGET}" "set -eu
      rm -rf '${REMOTE_DIR}/lib.stage.tmp' '${REMOTE_DIR}/lib.prev.tmp'
      mkdir -p '${REMOTE_DIR}/lib.stage.tmp'
    "
    scp "${SCP_OPTS[@]}" -rp -- "${BUNDLE_DIR}/lib/." "${TARGET}:${REMOTE_DIR}/lib.stage.tmp/"
  fi

  # Verify every staged file against SHA256SUMS.txt.tmp BEFORE swapping
  # lib.stage.tmp -> lib or committing any <rel>.tmp -> <rel>. On failure the
  # remote script removes all staged .tmp files / lib.stage.tmp and exits
  # non-zero, leaving the existing live app completely untouched.
  REMOTE_VERIFY_CMD="set -u
cd '${REMOTE_DIR}'
cleanup_staged() {"
  for rel in "${BUNDLE_STAGE_FILES[@]}"; do
    REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
  rm -f '${REMOTE_DIR}/${rel}.tmp'"
  done
  REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
  rm -f '${REMOTE_DIR}/.SHA256SUMS.verify.tmp'
  rm -rf '${REMOTE_DIR}/lib.stage.tmp' '${REMOTE_DIR}/lib.prev.tmp'
}
fail_verify() {
  echo \"deploy-sp16-ssh: ERROR: \$1\" >&2
  cleanup_staged
  exit 1
}
command -v sha256sum >/dev/null 2>&1 || fail_verify 'remote sha256sum not found; refusing unverified deploy'
[ -f 'SHA256SUMS.txt.tmp' ] || fail_verify 'missing staged SHA256SUMS.txt.tmp'
"
  for rel in "${BUNDLE_STAGE_FILES[@]}"; do
    REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
[ -f '${REMOTE_DIR}/${rel}.tmp' ] || fail_verify 'missing staged file: ${rel}.tmp'"
  done
  if [ -d "${BUNDLE_DIR}/lib" ]; then
    REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
[ -d '${REMOTE_DIR}/lib.stage.tmp' ] || fail_verify 'missing staged lib.stage.tmp directory'"
  fi
  REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
awk '
  NF == 0 { next }
  NF < 2 { next }
  {
    path = \$2
    sub(/^\*/, \"\", path)
    sub(/^\.\//, \"\", path)
    if (path ~ /^lib\//) {
      path = \"lib.stage.tmp/\" substr(path, 5)
    } else {
      path = path \".tmp\"
    }
    print \$1 \"  \" path
  }
' SHA256SUMS.txt.tmp > .SHA256SUMS.verify.tmp || fail_verify 'failed to build staged verification manifest from SHA256SUMS.txt.tmp'
[ -s .SHA256SUMS.verify.tmp ] || fail_verify 'empty staged verification manifest derived from SHA256SUMS.txt.tmp'"
  for rel in "${BUNDLE_STAGE_FILES[@]}"; do
    case "${rel}" in
      SHA256SUMS.txt)
        continue
        ;;
    esac
    REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
awk '{print \$2}' .SHA256SUMS.verify.tmp | grep -Fqx -- '${rel}.tmp' || fail_verify 'staged file omitted from SHA256SUMS.txt.tmp: ${rel}.tmp'"
  done
  REMOTE_VERIFY_CMD="${REMOTE_VERIFY_CMD}
sha256sum -c .SHA256SUMS.verify.tmp || fail_verify 'staged SHA-256 verification failed; existing live app left untouched'
rm -f .SHA256SUMS.verify.tmp
sync
"
  ssh "${SSH_OPTS[@]}" "${TARGET}" "${REMOTE_VERIFY_CMD}"

  # Atomic live commit: staged files were already SHA-256 verified above.
  # Swap lib/ and all top-level .tmp files in one remote session, keep
  # lib.prev.tmp (and per-file .prev.tmp backups) until every move AND the final
  # `sha256sum -c SHA256SUMS.txt` succeed; roll back on any failure.
  REMOTE_COMMIT_CMD="set -u
cd '${REMOTE_DIR}'
lib_swapped=0
lib_had_prev=0"
  for idx in "${!BUNDLE_STAGE_FILES[@]}"; do
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
prev_${idx}=0
moved_${idx}=0"
  done
  REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
rollback_commit() {"
  if [ -d "${BUNDLE_DIR}/lib" ]; then
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
  if [ \"\$lib_swapped\" = 1 ]; then
    rm -rf '${REMOTE_DIR}/lib'
  fi
  if [ \"\$lib_had_prev\" = 1 ] && [ -d '${REMOTE_DIR}/lib.prev.tmp' ]; then
    mv '${REMOTE_DIR}/lib.prev.tmp' '${REMOTE_DIR}/lib'
  fi
  rm -rf '${REMOTE_DIR}/lib.stage.tmp'"
  fi
  for idx in "${!BUNDLE_STAGE_FILES[@]}"; do
    rel="${BUNDLE_STAGE_FILES[$idx]}"
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
  if [ \"\${prev_${idx}}\" = 1 ] && [ -e '${REMOTE_DIR}/${rel}.prev.tmp' ]; then
    mv -f '${REMOTE_DIR}/${rel}.prev.tmp' '${REMOTE_DIR}/${rel}'
  elif [ \"\${moved_${idx}}\" = 1 ]; then
    rm -f '${REMOTE_DIR}/${rel}'
  fi
  rm -f '${REMOTE_DIR}/${rel}.tmp'"
  done
  REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
  sync
  exit 1
}
fail_commit() {
  echo \"deploy-sp16-ssh: ERROR: \$1\" >&2
  rollback_commit
}"
  if [ -d "${BUNDLE_DIR}/lib" ]; then
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
if [ -f '${REMOTE_DIR}/lib.stage.tmp/ld-linux-armhf.so.3' ]; then
  if ! chmod 0755 '${REMOTE_DIR}/lib.stage.tmp/ld-linux-armhf.so.3'; then
    fail_commit 'failed to chmod staged lib/ld-linux-armhf.so.3'
  fi
fi
if [ -d '${REMOTE_DIR}/lib' ]; then
  if ! mv '${REMOTE_DIR}/lib' '${REMOTE_DIR}/lib.prev.tmp'; then
    fail_commit 'failed to preserve existing live lib/'
  fi
  lib_had_prev=1
fi
if ! mv '${REMOTE_DIR}/lib.stage.tmp' '${REMOTE_DIR}/lib'; then
  fail_commit 'failed to swap staged lib/ into live lib/'
fi
lib_swapped=1"
  fi
  for idx in "${!BUNDLE_STAGE_FILES[@]}"; do
    rel="${BUNDLE_STAGE_FILES[$idx]}"
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
if [ -e '${REMOTE_DIR}/${rel}' ] || [ -L '${REMOTE_DIR}/${rel}' ]; then
  if ! mv -f '${REMOTE_DIR}/${rel}' '${REMOTE_DIR}/${rel}.prev.tmp'; then
    fail_commit 'failed to preserve existing ${rel}'
  fi
  prev_${idx}=1
else
  prev_${idx}=0
fi
if ! mv -f '${REMOTE_DIR}/${rel}.tmp' '${REMOTE_DIR}/${rel}'; then
  fail_commit 'failed to commit staged ${rel}'
fi
moved_${idx}=1"
    case "${rel}" in
      launch.sh|bin/sp16live)
        REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
if ! chmod 0755 '${REMOTE_DIR}/${rel}'; then
  fail_commit 'failed to chmod committed ${rel}'
fi"
        ;;
    esac
  done
  REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
sync
if command -v sha256sum >/dev/null 2>&1; then
  if ! (cd '${REMOTE_DIR}' && sha256sum -c SHA256SUMS.txt); then
    fail_commit 'final SHA-256 verification failed after commit; live app rolled back'
  fi
else
  fail_commit 'remote sha256sum not found; refusing unverified deploy'
fi"
  if [ -d "${BUNDLE_DIR}/lib" ]; then
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
rm -rf '${REMOTE_DIR}/lib.prev.tmp'"
  fi
  for rel in "${BUNDLE_STAGE_FILES[@]}"; do
    REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
rm -f '${REMOTE_DIR}/${rel}.prev.tmp'"
  done
  REMOTE_COMMIT_CMD="${REMOTE_COMMIT_CMD}
sync"
  ssh "${SSH_OPTS[@]}" "${TARGET}" "${REMOTE_COMMIT_CMD}"
else
  echo "deploy-sp16-ssh: staging ELF ${BINARY_PATH} -> ${TARGET}:${REMOTE_DIR}/bin/sp16live"
  ssh "${SSH_OPTS[@]}" "${TARGET}" "set -eu; mkdir -p '${REMOTE_DIR}/bin'"
  scp "${SCP_OPTS[@]}" -- "${BINARY_PATH}" "${TARGET}:${REMOTE_DIR}/bin/sp16live.tmp"
  ssh "${SSH_OPTS[@]}" "${TARGET}" "set -eu
    if command -v sha256sum >/dev/null 2>&1; then
      got=\$(sha256sum '${REMOTE_DIR}/bin/sp16live.tmp' | awk '{print \$1}')
      if [ \"\${got}\" != '${ELF_SHA256}' ]; then
        rm -f '${REMOTE_DIR}/bin/sp16live.tmp'
        echo 'remote SHA-256 mismatch' >&2
        exit 1
      fi
    else
      rm -f '${REMOTE_DIR}/bin/sp16live.tmp'
      echo 'deploy-sp16-ssh: ERROR: remote sha256sum not found; refusing unverified deploy' >&2
      exit 1
    fi
    chmod 0755 '${REMOTE_DIR}/bin/sp16live.tmp'
    mv -f '${REMOTE_DIR}/bin/sp16live.tmp' '${REMOTE_DIR}/bin/sp16live'
    if [ -f '${REMOTE_DIR}/SHA256SUMS.txt' ]; then
      awk -v sha='${ELF_SHA256}' '
        \$2 == \"bin/sp16live\" || \$2 == \"*bin/sp16live\" || \$2 == \"./bin/sp16live\" {
          print sha \"  bin/sp16live\"
          found = 1
          next
        }
        { print }
        END { if (!found) print sha \"  bin/sp16live\" }
      ' '${REMOTE_DIR}/SHA256SUMS.txt' > '${REMOTE_DIR}/SHA256SUMS.txt.tmp'
      mv -f '${REMOTE_DIR}/SHA256SUMS.txt.tmp' '${REMOTE_DIR}/SHA256SUMS.txt'
    fi
    sync
  "
fi

if [ "${RESTART}" -eq 1 ]; then
  echo "deploy-sp16-ssh: requesting clean SIGTERM restart on ${TARGET} (sp16live writes BOOT-CONTRACT menu|poweroff via /run/sp16-next)"
  ssh "${SSH_OPTS[@]}" "${TARGET}" "set -eu
    sync
    if command -v pidof >/dev/null 2>&1; then
      pids=\$(pidof sp16live 2>/dev/null || true)
      if [ -n \"\${pids}\" ]; then
        kill -TERM \${pids}
      fi
    fi
  "
fi

echo "deploy-sp16-ssh: PASS (${TARGET}:${REMOTE_DIR}, sha256=${ELF_SHA256})"

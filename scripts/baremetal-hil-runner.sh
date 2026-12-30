#!/usr/bin/env bash
# Wave H6-02: read-only bare-metal HIL collector for TORAIZ SP-16 (Linux 6.12 LTS).
#
# Safety: ZERO-FLASH. Only reads from the SP-16; never writes to flash/mtd/ubi/mmcblk0/watchdog.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"

DEFAULT_LINK_LOCAL="169.254.16.16"
HOST="${SP16_IP:-$DEFAULT_LINK_LOCAL}"
PHASE=""
OUT_DIR=""
USB_MIDI_DEV=""
WITH_TRACING=0
DRY_RUN=0
REMOTE_USER="${SP16_SSH_USER:-root}"
REMOTE_PORT="${SP16_SSH_PORT:-22}"
SSH_KEY="${SP16_SSH_KEY:-}"
REMOTE_SUITE_DIR="${SP16_REMOTE_SUITE_DIR:-/mnt/sp16/sp16live/telemetry/hil-runner}"

usage() {
  cat <<'EOF'
Usage:
  scripts/baremetal-hil-runner.sh --phase <P0|P1|P2|P3|P4|P5|P6|all> [options]

Options:
      --phase <phase>       Bare-metal phase to run/collect (required)
      --out <local_dir>     Local output directory (default: ./sp16-hil-<timestamp>)
      --usb-midi-dev <dev>  Optional USB-B MIDI device; runs scripts/usb_b_midi_stress.py during P4/P6
      --with-tracing        Run paired tracing-ON timerlat/osnoise + tracing-OFF control run
      --dry-run             Validate args and print planned SSH/collection commands (no live SP-16 needed)
  -h, --help                Show this help text
EOF
}

die() {
  echo "baremetal-hil-runner: ERROR: $*" >&2
  exit 1
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --phase)
      [ "$#" -ge 2 ] || die "missing value for $1"
      PHASE="$2"
      shift 2
      ;;
    --out)
      [ "$#" -ge 2 ] || die "missing value for $1"
      OUT_DIR="$2"
      shift 2
      ;;
    --usb-midi-dev)
      [ "$#" -ge 2 ] || die "missing value for $1"
      USB_MIDI_DEV="$2"
      shift 2
      ;;
    --with-tracing)
      WITH_TRACING=1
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
      echo "baremetal-hil-runner: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[ -n "${PHASE}" ] || { usage >&2; die "--phase is required"; }

case "${PHASE}" in
  P0|p0|P1|p1|P2|p2|P3|p3|P4|p4|P5|p5|P6|p6|all|ALL) ;;
  *) die "invalid --phase '${PHASE}' (expected P0|P1|P2|P3|P4|P5|P6|all)" ;;
esac
PHASE_UPPER="$(printf '%s' "${PHASE}" | tr '[:lower:]' '[:upper:]')"

if [ -z "${OUT_DIR}" ]; then
  OUT_DIR="${REPO_ROOT}/sp16-hil-$(date -u +%Y%m%d-%H%M%S)"
fi

# SSH options (key-only / Dropbear ephemeral host keys per boot).
SSH_OPTS=(-o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5)
SCP_OPTS=(-o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5)
if [ "${REMOTE_PORT}" != "22" ]; then
  SSH_OPTS=(-p "${REMOTE_PORT}" "${SSH_OPTS[@]}")
  SCP_OPTS=(-P "${REMOTE_PORT}" "${SCP_OPTS[@]}")
fi
if [ -n "${SSH_KEY}" ]; then
  [ -f "${SSH_KEY}" ] || die "SSH key file not found: ${SSH_KEY}"
  SSH_OPTS+=(-i "${SSH_KEY}")
  SCP_OPTS+=(-i "${SSH_KEY}")
fi

TARGET="${REMOTE_USER}@${HOST}"

# Phase inclusion helpers.
RUN_USB_MIDI=0
case "${PHASE_UPPER}" in
  P4|P6|ALL)
    if [ -n "${USB_MIDI_DEV}" ]; then
      RUN_USB_MIDI=1
    fi
    ;;
esac

if [ "${DRY_RUN}" -eq 1 ]; then
  echo "baremetal-hil-runner: DRY-RUN PASS"
  echo "  phase:        ${PHASE_UPPER}"
  echo "  host:         ${TARGET} (port ${REMOTE_PORT})"
  echo "  out_dir:      ${OUT_DIR}"
  echo "  remote_suite: ${REMOTE_SUITE_DIR}"
  echo "  ssh_opts:     ${SSH_OPTS[*]}"
  echo "  planned commands:"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'mkdir -p ${REMOTE_SUITE_DIR}'"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'sp16live --baremetal-suite ${PHASE_UPPER} --out ${REMOTE_SUITE_DIR}'"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat /sys/fs/pstore/*' > ${OUT_DIR}/pstore.txt"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'dmesg' > ${OUT_DIR}/dmesg.txt"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'test -e /run/sp16-audio-snapshot && cat /run/sp16-audio-snapshot' > ${OUT_DIR}/sp16-audio-snapshot"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'test -e /run/sp16-timer-snapshot && cat /run/sp16-timer-snapshot' > ${OUT_DIR}/sp16-timer-snapshot"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat /run/sp16-app-status.json' > ${OUT_DIR}/sp16-app-status.json"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat /sys/kernel/debug/pioneer_PU_stats' > ${OUT_DIR}/pioneer_PU_stats"
  echo "    scp ${SCP_OPTS[*]} -r ${TARGET}:${REMOTE_SUITE_DIR} ${OUT_DIR}/baremetal-suite"
  if [ "${RUN_USB_MIDI}" -eq 1 ]; then
    echo "    python3 ${REPO_ROOT}/scripts/usb_b_midi_stress.py --device ${USB_MIDI_DEV} > ${OUT_DIR}/usb_b_midi_stress.json"
  fi
  if [ "${WITH_TRACING}" -eq 1 ]; then
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'rtla timerlat -u -d 10s' > ${OUT_DIR}/timerlat-tracing-on.txt   # tracing ON"
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'rtla osnoise -d 10s' > ${OUT_DIR}/osnoise-tracing-on.txt       # tracing ON"
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'rtla timerlat -u -d 10s' > ${OUT_DIR}/timerlat-tracing-off.txt  # tracing OFF control"
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'rtla osnoise -d 10s' > ${OUT_DIR}/osnoise-tracing-off.txt       # tracing OFF control"
  fi
  echo "    python3 ${REPO_ROOT}/scripts/analyze-telemetry.py ${OUT_DIR}"
  exit 0
fi

command -v ssh >/dev/null 2>&1 || die "ssh not found in PATH"
command -v scp >/dev/null 2>&1 || die "scp not found in PATH"

mkdir -p "${OUT_DIR}"

# Run remote bare-metal suite (read-only on target, writes to /mnt/sp16 FAT32 USB).
ssh "${SSH_OPTS[@]}" "${TARGET}" "set -eu
  mkdir -p '${REMOTE_SUITE_DIR}'
  if command -v sp16live >/dev/null 2>&1; then
    sp16live --baremetal-suite ${PHASE_UPPER} --out '${REMOTE_SUITE_DIR}'
  elif [ -x /mnt/usb/apps/sp16live/bin/sp16live ]; then
    /mnt/usb/apps/sp16live/bin/sp16live --baremetal-suite ${PHASE_UPPER} --out '${REMOTE_SUITE_DIR}'
  else
    echo 'sp16live binary not found on target' >&2
    exit 1
  fi
"

# Collect read-only artifacts.
set +e
ssh "${SSH_OPTS[@]}" "${TARGET}" "cat /sys/fs/pstore/*" > "${OUT_DIR}/pstore.txt" 2>/dev/null
ssh "${SSH_OPTS[@]}" "${TARGET}" "dmesg" > "${OUT_DIR}/dmesg.txt" 2>/dev/null
ssh "${SSH_OPTS[@]}" "${TARGET}" "if [ -e /run/sp16-audio-snapshot ]; then cat /run/sp16-audio-snapshot; fi" > "${OUT_DIR}/sp16-audio-snapshot" 2>/dev/null
ssh "${SSH_OPTS[@]}" "${TARGET}" "if [ -e /run/sp16-timer-snapshot ]; then cat /run/sp16-timer-snapshot; fi" > "${OUT_DIR}/sp16-timer-snapshot" 2>/dev/null
ssh "${SSH_OPTS[@]}" "${TARGET}" "cat /run/sp16-app-status.json" > "${OUT_DIR}/sp16-app-status.json" 2>/dev/null
ssh "${SSH_OPTS[@]}" "${TARGET}" "cat /sys/kernel/debug/pioneer_PU_stats" > "${OUT_DIR}/pioneer_PU_stats" 2>/dev/null
set -e

# Collect remote bare-metal suite directory.
rm -rf "${OUT_DIR}/baremetal-suite"
scp "${SCP_OPTS[@]}" -r "${TARGET}:${REMOTE_SUITE_DIR}" "${OUT_DIR}/baremetal-suite" 2>/dev/null || true

# Optional USB-B MIDI stress (P4/P6).
if [ "${RUN_USB_MIDI}" -eq 1 ]; then
  python3 "${REPO_ROOT}/scripts/usb_b_midi_stress.py" --device "${USB_MIDI_DEV}" > "${OUT_DIR}/usb_b_midi_stress.json" 2>/dev/null || true
fi

# Optional paired tracing runs.
if [ "${WITH_TRACING}" -eq 1 ]; then
  set +e
  ssh "${SSH_OPTS[@]}" "${TARGET}" "rtla timerlat -u -d 10s" > "${OUT_DIR}/timerlat-tracing-on.txt" 2>&1
  ssh "${SSH_OPTS[@]}" "${TARGET}" "rtla osnoise -d 10s" > "${OUT_DIR}/osnoise-tracing-on.txt" 2>&1
  ssh "${SSH_OPTS[@]}" "${TARGET}" "rtla timerlat -u -d 10s" > "${OUT_DIR}/timerlat-tracing-off.txt" 2>&1
  ssh "${SSH_OPTS[@]}" "${TARGET}" "rtla osnoise -d 10s" > "${OUT_DIR}/osnoise-tracing-off.txt" 2>&1
  set -e
fi

# Analyze collected telemetry.
python3 "${REPO_ROOT}/scripts/analyze-telemetry.py" "${OUT_DIR}"

echo "baremetal-hil-runner: PASS (artifacts in ${OUT_DIR})"

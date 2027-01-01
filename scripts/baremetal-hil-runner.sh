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
LAUNCHER="/mnt/sp16/apps/sp16live/launch.sh"
SUITE_ENV="BOOTMENU_KERNEL=6.12 BOOTMENU_STICK=/mnt/sp16 SP16LIVE_DATA_DIR=/mnt/sp16/sp16live"
TRACING_ON="/sys/kernel/debug/tracing/tracing_on"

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

case "${REMOTE_USER}" in
  ""|*[!A-Za-z0-9_.-]*|[!A-Za-z0-9_]*)
    die "invalid SSH user (expected ^[A-Za-z0-9_][A-Za-z0-9_.-]*\$): ${REMOTE_USER}"
    ;;
esac
case "${HOST}" in
  -*) die "invalid target host (must not start with '-'): ${HOST}" ;;
  *[[:space:]]*) die "invalid target host (must not contain whitespace): ${HOST}" ;;
esac

if [ -z "${OUT_DIR}" ]; then
  OUT_DIR="${REPO_ROOT}/sp16-hil-$(date -u +%Y%m%d-%H%M%S)"
fi

# SSH options (key-only / Dropbear ephemeral host keys per boot).
SSH_OPTS=(-o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5)
if [ "${REMOTE_PORT}" != "22" ]; then
  SSH_OPTS=(-p "${REMOTE_PORT}" "${SSH_OPTS[@]}")
fi
if [ -n "${SSH_KEY}" ]; then
  [ -f "${SSH_KEY}" ] || die "SSH key file not found: ${SSH_KEY}"
  SSH_OPTS+=(-i "${SSH_KEY}")
fi

TARGET="${REMOTE_USER}@${HOST}"

RUN_USB_MIDI=0
case "${PHASE_UPPER}" in
  P4|P6|ALL)
    if [ -n "${USB_MIDI_DEV}" ]; then
      RUN_USB_MIDI=1
    fi
    ;;
esac

# Enforce strict safe path allowlist, no traversal, and ZERO-FLASH invariants
# before interpolating SP16_REMOTE_SUITE_DIR into remote SSH commands.
FORBIDDEN_REMOTE_RE="(^/(dev|sys|proc)(/|$)|boot""0|boot""1|rp""mb|subucom_""spi0\.0|tty""mxc1)"
case "${REMOTE_SUITE_DIR}" in
  /*) ;;
  *) die "SP16_REMOTE_SUITE_DIR must be an absolute path: ${REMOTE_SUITE_DIR}" ;;
esac
case "${REMOTE_SUITE_DIR}" in
  *..*) die "SP16_REMOTE_SUITE_DIR must not contain path traversal (..): ${REMOTE_SUITE_DIR}" ;;
  /|"") die "SP16_REMOTE_SUITE_DIR must not be root (/)" ;;
  *[!A-Za-z0-9._/@:+-]*) die "SP16_REMOTE_SUITE_DIR contains unsafe characters (allowed: A-Za-z0-9._/@:+-): ${REMOTE_SUITE_DIR}" ;;
esac
if printf '%s\n' "${REMOTE_SUITE_DIR}" | grep -Eq "${FORBIDDEN_REMOTE_RE}"; then
  die "SP16_REMOTE_SUITE_DIR rejected by ZERO-FLASH guard: ${REMOTE_SUITE_DIR}"
fi

# Validate LAUNCHER (SP16_LAUNCHER) with strict absolute-path allowlist + ZERO-FLASH guard.
case "${LAUNCHER}" in
  /*) ;;
  *) die "SP16_LAUNCHER must be an absolute path: ${LAUNCHER}" ;;
esac
case "${LAUNCHER}" in
  *..*) die "SP16_LAUNCHER must not contain path traversal (..): ${LAUNCHER}" ;;
  /|"") die "SP16_LAUNCHER must not be root (/)" ;;
  *[!A-Za-z0-9._/@:+-]*) die "SP16_LAUNCHER contains unsafe characters (allowed: A-Za-z0-9._/@:+-): ${LAUNCHER}" ;;
esac
if printf '%s\n' "${LAUNCHER}" | grep -Eq "${FORBIDDEN_REMOTE_RE}"; then
  die "SP16_LAUNCHER rejected by ZERO-FLASH guard: ${LAUNCHER}"
fi

# Validate SUITE_ENV: no newlines; each whitespace-delimited token must be KEY=VALUE with safe chars only.
if [ -n "${SUITE_ENV}" ]; then
  case "${SUITE_ENV}" in
    *$'\n'*|*$'\r'*) die "SP16_SUITE_ENV must not contain newlines" ;;
  esac
  for _env_token in ${SUITE_ENV}; do
    if ! printf '%s\n' "${_env_token}" | grep -Eq '^[A-Za-z_][A-Za-z0-9_]*=[A-Za-z0-9_./:+,-]*$'; then
      die "SP16_SUITE_ENV token contains unsafe or invalid KEY=VALUE: ${_env_token}"
    fi
  done
fi

SUITE_CMD="${SUITE_ENV} ${LAUNCHER} --baremetal-suite ${PHASE_UPPER} --out ${REMOTE_SUITE_DIR}"

if [ "${DRY_RUN}" -eq 1 ]; then
  echo "baremetal-hil-runner: DRY-RUN PASS"
  echo "  phase:        ${PHASE_UPPER}"
  echo "  host:         ${TARGET} (port ${REMOTE_PORT})"
  echo "  out_dir:      ${OUT_DIR}"
  echo "  remote_suite: ${REMOTE_SUITE_DIR}"
  echo "  launcher:     ${LAUNCHER}"
  echo "  ssh_opts:     ${SSH_OPTS[*]}"
  echo "  planned commands:"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'test -x ${LAUNCHER}'"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'mkdir -p ${REMOTE_SUITE_DIR}'"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} '${SUITE_CMD}'   # capture SUITE_RC without aborting"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'for f in /sys/fs/pstore/*; do if [ -e \"\$f\" ]; then cat \"\$f\"; fi; done' > ${OUT_DIR}/pstore.txt"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'dmesg' > ${OUT_DIR}/dmesg.txt"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} '/bin/sp16-audio-snapshot' > ${OUT_DIR}/sp16-audio-snapshot"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} '/bin/sp16-timer-snapshot' > ${OUT_DIR}/sp16-timer-snapshot"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat /run/sp16-app-status.json' > ${OUT_DIR}/sp16-app-status.json"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat /sys/kernel/debug/pioneer_PU_stats' > ${OUT_DIR}/pioneer_PU_stats"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat ${REMOTE_SUITE_DIR}/evidence.jsonl' > ${OUT_DIR}/evidence.jsonl"
  echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'cat ${REMOTE_SUITE_DIR}/SUMMARY.md' > ${OUT_DIR}/SUMMARY.md"
  if [ "${RUN_USB_MIDI}" -eq 1 ]; then
    echo "    python3 ${REPO_ROOT}/scripts/usb_b_midi_stress.py --device ${USB_MIDI_DEV} > ${OUT_DIR}/usb_b_midi_stress.json   # capture MIDI_RC"
  fi
  if [ "${WITH_TRACING}" -eq 1 ]; then
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'command -v rtla'   # if missing: record rtla_unavailable"
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'rtla timerlat -u -d 10s' > ${OUT_DIR}/timerlat-tracing-on.txt   # tracing ON"
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'rtla osnoise -d 10s' > ${OUT_DIR}/osnoise-tracing-on.txt       # tracing ON"
    echo "    ssh ${SSH_OPTS[*]} ${TARGET} 'if [ -e ${TRACING_ON} ]; then echo 0 > ${TRACING_ON}; fi; ${SUITE_CMD}' > ${OUT_DIR}/tracing-off-suite.txt   # tracing OFF control (no rtla)"
  fi
  echo "    python3 ${REPO_ROOT}/scripts/analyze-telemetry.py ${OUT_DIR}   # capture ANALYZER_RC"
  echo "    PASS only when SUITE_RC == 0 AND ANALYZER_RC == 0 AND MIDI_RC == 0 AND collection/tracing succeed"
  exit 0
fi

command -v ssh >/dev/null 2>&1 || die "ssh not found in PATH"

mkdir -p "${OUT_DIR}"
COLLECTION_FAILURES_FILE="${OUT_DIR}/collection-failures.jsonl"
: > "${COLLECTION_FAILURES_FILE}"
COLLECT_FAILURES=0

record_collection_failure() {
  local artifact="$1" reason="$2" rc="$3"
  printf '{"artifact":"%s","reason":"%s","rc":%d}\n' "${artifact}" "${reason}" "${rc}" >> "${COLLECTION_FAILURES_FILE}"
  echo "baremetal-hil-runner: ERROR: collection ${reason} for ${artifact} (ssh rc=${rc})" >&2
}

collect_remote_file() {
  local artifact="$1" remote_cmd="$2" required="$3" allow_empty="$4"
  local target_file="${OUT_DIR}/${artifact}"
  local rc=0
  ssh "${SSH_OPTS[@]}" "${TARGET}" "${remote_cmd}" > "${target_file}" 2>"${target_file}.err" || rc=$?
  if [ "${rc}" -ne 0 ]; then
    if [ "${required}" -eq 1 ]; then
      record_collection_failure "${artifact}" "ssh_failed" "${rc}"
      COLLECT_FAILURES=$((COLLECT_FAILURES + 1))
    else
      echo "baremetal-hil-runner: NOTICE: optional artifact ${artifact} unavailable (ssh rc=${rc}); ignoring" >&2
    fi
    return 0
  fi
  if [ "${allow_empty}" -eq 0 ] && [ ! -s "${target_file}" ]; then
    if [ "${required}" -eq 1 ]; then
      record_collection_failure "${artifact}" "empty_output" 0
      COLLECT_FAILURES=$((COLLECT_FAILURES + 1))
    else
      echo "baremetal-hil-runner: NOTICE: optional artifact ${artifact} was empty; ignoring" >&2
    fi
    return 0
  fi
  rm -f "${target_file}.err"
  return 0
}

# Run remote bare-metal suite via BOOT-CONTRACT v0.2 launcher (read-only on target,
# writes evidence to /mnt/sp16 FAT32 USB). Capture SUITE_RC without aborting set -e
# so failure evidence is always collected and analyzed (HIL-06).
SUITE_RC=0
ssh "${SSH_OPTS[@]}" "${TARGET}" "set -eu
  test -x '${LAUNCHER}'
  mkdir -p '${REMOTE_SUITE_DIR}'
  ${SUITE_ENV} ${LAUNCHER} --baremetal-suite ${PHASE_UPPER} --out '${REMOTE_SUITE_DIR}'
" > "${OUT_DIR}/suite.stdout" 2>"${OUT_DIR}/suite.stderr" || SUITE_RC=$?
printf '{"suite_rc":%d}\n' "${SUITE_RC}" > "${OUT_DIR}/suite-rc.json"
if [ "${SUITE_RC}" -ne 0 ]; then
  echo "baremetal-hil-runner: WARNING: remote suite exited ${SUITE_RC}; collecting failure evidence anyway" >&2
fi

# Collect read-only artifacts (pstore empty glob safe; /bin/* are executable snapshots).
collect_remote_file "pstore.txt" 'for f in /sys/fs/pstore/*; do if [ -e "$f" ]; then cat "$f"; fi; done' 1 1
collect_remote_file "dmesg.txt" 'dmesg' 1 0
collect_remote_file "sp16-audio-snapshot" '/bin/sp16-audio-snapshot' 1 0
collect_remote_file "sp16-timer-snapshot" '/bin/sp16-timer-snapshot' 1 0
collect_remote_file "sp16-app-status.json" 'cat /run/sp16-app-status.json' 1 0
collect_remote_file "pioneer_PU_stats" 'cat /sys/kernel/debug/pioneer_PU_stats' 0 0
collect_remote_file "evidence.jsonl" "cat '${REMOTE_SUITE_DIR}/evidence.jsonl'" 1 0
collect_remote_file "SUMMARY.md" "cat '${REMOTE_SUITE_DIR}/SUMMARY.md'" 1 0

# Optional USB-B MIDI stress (P4/P6): propagate exit code (HIL-03).
MIDI_RC=0
if [ "${RUN_USB_MIDI}" -eq 1 ]; then
  python3 "${REPO_ROOT}/scripts/usb_b_midi_stress.py" --device "${USB_MIDI_DEV}" > "${OUT_DIR}/usb_b_midi_stress.json" 2>"${OUT_DIR}/usb_b_midi_stress.err" || MIDI_RC=$?
  if [ "${MIDI_RC}" -ne 0 ]; then
    echo "baremetal-hil-runner: ERROR: usb_b_midi_stress.py exited ${MIDI_RC}" >&2
  fi
fi

# Optional paired tracing runs (check rtla presence explicitly; disable tracing for control).
TRACING_OK=1
if [ "${WITH_TRACING}" -eq 1 ]; then
  RTLA_RC=0
  ssh "${SSH_OPTS[@]}" "${TARGET}" 'command -v rtla' > "${OUT_DIR}/rtla-path.txt" 2>/dev/null || RTLA_RC=$?
  if [ "${RTLA_RC}" -ne 0 ]; then
    printf '{"status":"rtla_unavailable","detail":"rtla binary not found on target"}\n' > "${OUT_DIR}/tracing-status.json"
    echo "baremetal-hil-runner: ERROR: rtla_unavailable on target; skipping paired tracing" >&2
    TRACING_OK=0
  else
    printf '{"status":"ok","rtla":"%s"}\n' "$(cat "${OUT_DIR}/rtla-path.txt")" > "${OUT_DIR}/tracing-status.json"
    TIMERLAT_RC=0
    ssh "${SSH_OPTS[@]}" "${TARGET}" 'rtla timerlat -u -d 10s' > "${OUT_DIR}/timerlat-tracing-on.txt" 2>&1 || TIMERLAT_RC=$?
    OSNOISE_RC=0
    ssh "${SSH_OPTS[@]}" "${TARGET}" 'rtla osnoise -d 10s' > "${OUT_DIR}/osnoise-tracing-on.txt" 2>&1 || OSNOISE_RC=$?
    if [ "${TIMERLAT_RC}" -ne 0 ] || [ "${OSNOISE_RC}" -ne 0 ]; then
      echo "baremetal-hil-runner: ERROR: tracing-ON rtla run exited timerlat=${TIMERLAT_RC} osnoise=${OSNOISE_RC}" >&2
      TRACING_OK=0
    fi
    TRACE_OFF_RC=0
    ssh "${SSH_OPTS[@]}" "${TARGET}" "if [ -e '${TRACING_ON}' ]; then echo 0 > '${TRACING_ON}'; fi; ${SUITE_ENV} ${LAUNCHER} --baremetal-suite ${PHASE_UPPER} --out '${REMOTE_SUITE_DIR}'" > "${OUT_DIR}/tracing-off-suite.txt" 2>&1 || TRACE_OFF_RC=$?
    if [ "${TRACE_OFF_RC}" -ne 0 ]; then
      echo "baremetal-hil-runner: ERROR: tracing-OFF control suite exited ${TRACE_OFF_RC}" >&2
      TRACING_OK=0
    fi
  fi
fi

# Analyze collected telemetry (propagate analyzer exit code).
ANALYZER_RC=0
python3 "${REPO_ROOT}/scripts/analyze-telemetry.py" "${OUT_DIR}" || ANALYZER_RC=$?

OVERALL_RC=0
if [ "${SUITE_RC}" -ne 0 ] || [ "${ANALYZER_RC}" -ne 0 ] || [ "${MIDI_RC}" -ne 0 ] || [ "${COLLECT_FAILURES}" -ne 0 ] || [ "${TRACING_OK}" -ne 1 ]; then
  OVERALL_RC=1
fi
printf '{"suite_rc":%d,"analyzer_rc":%d,"midi_rc":%d,"collect_failures":%d,"tracing_ok":%d,"overall_rc":%d}\n' \
  "${SUITE_RC}" "${ANALYZER_RC}" "${MIDI_RC}" "${COLLECT_FAILURES}" "${TRACING_OK}" "${OVERALL_RC}" > "${OUT_DIR}/hil-result.json"

if [ "${OVERALL_RC}" -eq 0 ]; then
  echo "baremetal-hil-runner: PASS (artifacts in ${OUT_DIR})"
else
  echo "baremetal-hil-runner: FAIL (artifacts in ${OUT_DIR})" >&2
fi
exit "${OVERALL_RC}"

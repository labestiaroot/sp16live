#!/usr/bin/env bash
# Verifies ARMv7 hard-float (armhf) ELF ABI and Cortex-A9 constraints
# (no hardware integer divide instructions / Tag_DIV_use not Allowed).
set -euo pipefail

if [ "$#" -ne 1 ] || [ -z "${1:-}" ]; then
  echo "Usage: $0 <path-to-armhf-elf>" >&2
  exit 2
fi

ELF_PATH="$1"
if [ ! -f "${ELF_PATH}" ]; then
  echo "verify-armhf-elf: file not found: ${ELF_PATH}" >&2
  exit 2
fi

if command -v arm-linux-gnueabihf-readelf >/dev/null 2>&1; then
  READELF="arm-linux-gnueabihf-readelf"
elif command -v readelf >/dev/null 2>&1; then
  READELF="readelf"
else
  echo "verify-armhf-elf: neither arm-linux-gnueabihf-readelf nor readelf found in PATH" >&2
  exit 1
fi

HEADER="$("${READELF}" -h "${ELF_PATH}")"
PROGS="$("${READELF}" -l "${ELF_PATH}")"
ATTRS="$("${READELF}" -A "${ELF_PATH}")"

fail() {
  echo "verify-armhf-elf: FAIL (${ELF_PATH}): $1" >&2
  exit 1
}

echo "${HEADER}" | grep -Eq '^[[:space:]]*Class:[[:space:]]+ELF32$' \
  || fail "expected Class: ELF32"

echo "${HEADER}" | grep -Eq '^[[:space:]]*Machine:[[:space:]]+ARM$' \
  || fail "expected Machine: ARM"

echo "${ATTRS}" | grep -Eq '^[[:space:]]*Tag_ABI_VFP_args:[[:space:]]+VFP registers$' \
  || fail "expected Tag_ABI_VFP_args: VFP registers (hard-float armhf)"

if echo "${ATTRS}" | grep -Eq '^[[:space:]]*Tag_DIV_use:'; then
  if ! echo "${ATTRS}" | grep -Eq '^[[:space:]]*Tag_DIV_use:[[:space:]]+Not allowed$'; then
    DIV_LINE="$(echo "${ATTRS}" | grep -E '^[[:space:]]*Tag_DIV_use:' | head -n 1)"
    fail "Cortex-A9 has no udiv/sdiv; forbidden attribute: ${DIV_LINE}"
  fi
fi

echo "${PROGS}" | grep -Fq '[Requesting program interpreter: /lib/ld-linux-armhf.so.3]' \
  || fail "expected dynamic linker /lib/ld-linux-armhf.so.3"

echo "verify-armhf-elf: PASS (${ELF_PATH}: ELF32 ARM, VFP registers, no hw-div, ld-linux-armhf.so.3)"

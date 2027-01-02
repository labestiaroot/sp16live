#!/bin/sh
# Dual-stage POSIX launcher for SP16:LIVE v3 (BusyBox 1.20.2 ash & Linux 6.12 LTS).
# Stage 1 (Linux 3.0.* via Boot Menu v1.3.0): delegates to ../live-kernel/launch-kernel.sh --app sp16live.
# Stage 2 (Linux 6.12.* via BOOT-CONTRACT v0.2 / sp16-app-init.sh): launches bundled armhf sp16live.
# Hardware-safety contract:
# - Sole watchdog owner is PID 1 /bin/sp16-wdog; never open the watchdog device.
# - Never alter hardware codec/PLL4 state via alsactl.
# - On clean exit or crash, ensure /run/sp16-next holds a valid target and log diagnostics to STDERR.
set -eu

APP_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"

# Propagate BOOT-CONTRACT v0.2 environment cleanly (do not override values).
[ -n "${BOOTMENU_UNIT:-}" ] && export BOOTMENU_UNIT
[ -n "${BOOTMENU_APP_ID:-}" ] && export BOOTMENU_APP_ID
[ -n "${BOOTMENU_APP_DIR:-}" ] && export BOOTMENU_APP_DIR
[ -n "${BOOTMENU_STICK:-}" ] && export BOOTMENU_STICK
[ -n "${HOME:-}" ] && export HOME
[ -n "${BOOTMENU_KERNEL:-}" ] && export BOOTMENU_KERNEL

if [ -n "${SP16LIVE_UNAME_R:-}" ]; then
  KREL="${SP16LIVE_UNAME_R}"
else
  KREL="$(uname -r 2>/dev/null || echo "")"
fi

case "${KREL}" in
  3.0.*)
    LIVE_KERNEL_DIR="${APP_DIR}/../live-kernel"
    if [ ! -d "${LIVE_KERNEL_DIR}" ] || [ ! -f "${LIVE_KERNEL_DIR}/launch-kernel.sh" ]; then
      printf 'sp16live: Stage 1 kernel handoff requires %s/launch-kernel.sh (not found)\n' "${LIVE_KERNEL_DIR}" >&2
      exit 2
    fi
    LIVE_KERNEL_DIR="$(CDPATH='' cd -- "${LIVE_KERNEL_DIR}" && pwd)"
    BOOTMENU_APP_DIR="${LIVE_KERNEL_DIR}"
    export BOOTMENU_APP_DIR
    [ -n "${BOOTMENU_UNIT:-}" ] && export BOOTMENU_UNIT
    [ -n "${BOOTMENU_APP_ID:-}" ] && export BOOTMENU_APP_ID
    [ -n "${BOOTMENU_STICK:-}" ] && export BOOTMENU_STICK
    [ -n "${HOME:-}" ] && export HOME
    [ -n "${BOOTMENU_KERNEL:-}" ] && export BOOTMENU_KERNEL
    exec /bin/sh "${LIVE_KERNEL_DIR}/launch-kernel.sh" --app sp16live "$@"
    ;;
esac

NEXT_FILE="${SP16_NEXT_PATH:-/run/sp16-next}"

write_sp16_next() {
  target_val="$1"
  next_dir="$(dirname -- "${NEXT_FILE}")"
  if [ -d "${next_dir}" ] && [ -w "${next_dir}" ]; then
    tmp_next="${NEXT_FILE}.tmp.$$"
    if printf '%s\n' "${target_val}" > "${tmp_next}" 2>/dev/null; then
      if ! mv -f "${tmp_next}" "${NEXT_FILE}" 2>/dev/null; then
        rm -f "${tmp_next}" 2>/dev/null || true
        printf 'sp16live: failed to commit %s=%s\n' "${NEXT_FILE}" "${target_val}" >&2
      fi
    else
      rm -f "${tmp_next}" 2>/dev/null || true
      printf 'sp16live: failed to stage %s=%s\n' "${NEXT_FILE}" "${target_val}" >&2
    fi
  else
    printf 'sp16live: %s is not writable; skipping %s=%s\n' "${next_dir}" "${NEXT_FILE}" "${target_val}" >&2
  fi
}

if [ -z "${LIBGL_DRIVERS_PATH:-}" ]; then
  LIBGL_DRIVERS_PATH="${APP_DIR}/lib/dri"
  export LIBGL_DRIVERS_PATH
fi

if [ -z "${EGL_PLATFORM:-}" ]; then
  EGL_PLATFORM="gbm"
  export EGL_PLATFORM
fi

if [ -z "${GBM_BACKENDS_PATH:-}" ] && [ -d "${APP_DIR}/lib/gbm" ]; then
  GBM_BACKENDS_PATH="${APP_DIR}/lib/gbm"
  export GBM_BACKENDS_PATH
fi

if [ -z "${__EGL_VENDOR_LIBRARY_FILENAMES:-}" ] && [ -f "${APP_DIR}/share/glvnd/egl_vendor.d/50_mesa.json" ]; then
  __EGL_VENDOR_LIBRARY_FILENAMES="${APP_DIR}/share/glvnd/egl_vendor.d/50_mesa.json"
  export __EGL_VENDOR_LIBRARY_FILENAMES
fi

if [ -z "${ALSA_CONFIG_PATH:-}" ] && [ -f "${APP_DIR}/share/alsa/alsa.conf" ]; then
  ALSA_CONFIG_PATH="${APP_DIR}/share/alsa/alsa.conf"
  export ALSA_CONFIG_PATH
fi

if [ -z "${SP16LIVE_DATA_DIR:-}" ]; then
  if [ "${BOOTMENU_KERNEL:-}" = "6.12" ] || [ -n "${BOOTMENU_STICK:-}" ]; then
    if [ -n "${HOME:-}" ]; then
      SP16LIVE_DATA_DIR="${HOME}"
    else
      SP16LIVE_DATA_DIR="${APP_DIR}/data"
    fi
  else
    SP16LIVE_DATA_DIR="${APP_DIR}/data"
  fi
fi
export SP16LIVE_DATA_DIR

BIN_PATH=""
BUNDLED_BIN=0
if [ -f "${APP_DIR}/bin/sp16live" ]; then
  BIN_PATH="${APP_DIR}/bin/sp16live"
  BUNDLED_BIN=1
elif [ -f "${APP_DIR}/sp16live" ]; then
  BIN_PATH="${APP_DIR}/sp16live"
  BUNDLED_BIN=1
elif command -v sp16live >/dev/null 2>&1; then
  BIN_PATH="$(command -v sp16live)"
fi

if [ -z "${BIN_PATH}" ]; then
  printf 'sp16live: executable not found at %s/bin/sp16live\n' "${APP_DIR}" >&2
  write_sp16_next "menu"
  exit 127
fi

LOADER_PATH=""
LIB_PATH=""
if [ "${BUNDLED_BIN}" -eq 1 ] && [ -x "${APP_DIR}/lib/ld-linux-armhf.so.3" ]; then
  LOADER_PATH="${APP_DIR}/lib/ld-linux-armhf.so.3"
  LIB_PATH="${APP_DIR}/lib"
  if [ -d "${APP_DIR}/lib/arm-linux-gnueabihf" ]; then
    LIB_PATH="${LIB_PATH}:${APP_DIR}/lib/arm-linux-gnueabihf"
  fi
fi

# Use `exec` so PID 1 sp16-app-init.sh APP_PID, SIGTERM, and dying() target sp16live directly.
# sp16live writes /run/sp16-next on clean exit, and sp16-app-init.sh defaults absent next -> menu.
if [ -n "${LOADER_PATH}" ]; then
  LD_LIBRARY_PATH="${LIB_PATH}${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
  export LD_LIBRARY_PATH
  exec "${LOADER_PATH}" --library-path "${LIB_PATH}" "${BIN_PATH}" "$@"
else
  exec "${BIN_PATH}" "$@"
fi

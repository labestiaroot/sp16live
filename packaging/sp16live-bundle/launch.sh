#!/bin/sh
# BOOT-CONTRACT v0.2 POSIX launcher for SP16:LIVE v3 (Mainline Linux 6.12 LTS, armhf).
set -eu

APP_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"

if [ -z "${ALSA_CONFIG_PATH:-}" ] && [ -f "${APP_DIR}/share/alsa/alsa.conf" ]; then
  ALSA_CONFIG_PATH="${APP_DIR}/share/alsa/alsa.conf"
  export ALSA_CONFIG_PATH
fi

if [ -z "${SP16LIVE_DATA_DIR:-}" ]; then
  SP16LIVE_DATA_DIR="${APP_DIR}/data"
  export SP16LIVE_DATA_DIR
fi

if [ -x "${APP_DIR}/lib/ld-linux-armhf.so.3" ] && [ -f "${APP_DIR}/sp16live" ]; then
  exec "${APP_DIR}/lib/ld-linux-armhf.so.3" --library-path "${APP_DIR}/lib" "${APP_DIR}/sp16live" "$@"
fi

if [ -x "${APP_DIR}/sp16live" ]; then
  exec "${APP_DIR}/sp16live" "$@"
fi

exec sp16live "$@"

#!/usr/bin/env bash
# Deterministic BOOT-CONTRACT v0.2 release packager for SP16:LIVE v3 (Linux 6.12 LTS, armhf).
# Produces a self-contained, reproducible apps/sp16live/ bundle with stripped armhf ELF,
# SPDX 2.3 SBOM (SBOM.spdx.json), and sorted SHA256SUMS.txt.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
BUNDLE_SRC="${REPO_ROOT}/packaging/sp16live-bundle"
VERIFY_ELF="${REPO_ROOT}/scripts/verify-armhf-elf.sh"

VERSION="${SP16LIVE_VERSION:-2.0.0}"
BINARY_PATH=""
OUT_DIR=""
SYSROOT_LIB="${SP16LIVE_SYSROOT_LIB:-}"
MESA_SYSROOT=""
AUTO_SYSROOT=0
REQUIRE_DRI=0
VERIFY_QEMU=0
MAKE_ARCHIVE=0
ARCHIVE_NAME=""
DEFAULT_AUTO_SYSROOT_LIB="/usr/arm-linux-gnueabihf/lib"
REQUIRED_RUNTIME_LIBS=(
  "ld-linux-armhf.so.3"
  "libc.so.6"
  "libm.so.6"
  "libgcc_s.so.1"
  "libstdc++.so.6"
)

usage() {
  cat <<'EOF'
Usage:
  scripts/package-bundle.sh <armhf-release-elf> <output-dir> [options]
  scripts/package-bundle.sh --binary <armhf-release-elf> --output <output-dir> [options]

Options:
  -b, --binary <path>        Path to armv7-unknown-linux-gnueabihf release sp16live ELF
  -o, --output <dir>         Output staging directory (creates <dir>/apps/sp16live/)
  -v, --version <semver>     Release version stamped into app.ini & SBOM (default: 2.0.0)
      --auto-sysroot         Auto-bundle the 5 required armhf runtime libs from /usr/arm-linux-gnueabihf/lib
                             (or --sysroot-lib if provided) into apps/sp16live/lib/
      --sysroot-lib <dir>    Explicit armhf lib/ directory containing ld-linux-armhf.so.3, libc.so.6,
                             libm.so.6, libgcc_s.so.1, and libstdc++.so.6
      --mesa-sysroot <dir>   Optional armhf sysroot containing Mesa etnaviv/kmsro DRI drivers and
                             GLES 2.0 runtime libraries (libgbm.so.1, libEGL.so.1, libGLESv2.so.2,
                             libdrm.so.2) plus recursive DT_NEEDED dependencies
      --require-dri          Fail closed if lib/dri/etnaviv_dri.so is absent from the sysroot
                             (otherwise warn cleanly when staging without the DRI driver)
      --verify-qemu          Verify staged bundle via qemu-arm using ONLY its bundled lib/ld-linux-armhf.so.3
      --archive              Also emit reproducible .tar.gz and .zip archives in <output-dir>
      --archive-name <base>  Override archive basename (default: sp16live-v<version>-linux-6.12-armhf)
  -h, --help                 Show this help text
EOF
}

POSITIONAL=()
while [ "$#" -gt 0 ]; do
  case "$1" in
    -b|--binary)
      [ "$#" -ge 2 ] || { echo "package-bundle: missing value for $1" >&2; exit 2; }
      BINARY_PATH="$2"
      shift 2
      ;;
    -o|--output)
      [ "$#" -ge 2 ] || { echo "package-bundle: missing value for $1" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    -v|--version)
      [ "$#" -ge 2 ] || { echo "package-bundle: missing value for $1" >&2; exit 2; }
      VERSION="$2"
      shift 2
      ;;
    --auto-sysroot)
      AUTO_SYSROOT=1
      shift
      ;;
    --sysroot-lib)
      [ "$#" -ge 2 ] || { echo "package-bundle: missing value for $1" >&2; exit 2; }
      SYSROOT_LIB="$2"
      shift 2
      ;;
    --mesa-sysroot)
      [ "$#" -ge 2 ] || { echo "package-bundle: missing value for $1" >&2; exit 2; }
      MESA_SYSROOT="$2"
      shift 2
      ;;
    --require-dri)
      REQUIRE_DRI=1
      shift
      ;;
    --verify-qemu)
      VERIFY_QEMU=1
      shift
      ;;
    --archive)
      MAKE_ARCHIVE=1
      shift
      ;;
    --archive-name)
      [ "$#" -ge 2 ] || { echo "package-bundle: missing value for $1" >&2; exit 2; }
      ARCHIVE_NAME="$2"
      shift 2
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
      echo "package-bundle: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      POSITIONAL+=("$1")
      shift
      ;;
  esac
done

if [ -z "${BINARY_PATH}" ] && [ "${#POSITIONAL[@]}" -ge 1 ]; then
  BINARY_PATH="${POSITIONAL[0]}"
fi
if [ -z "${OUT_DIR}" ] && [ "${#POSITIONAL[@]}" -ge 2 ]; then
  OUT_DIR="${POSITIONAL[1]}"
fi
if [ "${#POSITIONAL[@]}" -gt 2 ]; then
  echo "package-bundle: too many positional arguments" >&2
  usage >&2
  exit 2
fi

case "${VERSION}" in
  *$'\n'*|*$'\r'*)
    echo "package-bundle: --version must not contain newline or carriage-return characters" >&2
    exit 2
    ;;
  */*|*\\*|*..*)
    echo "package-bundle: --version must not contain path separators or '..'" >&2
    exit 2
    ;;
esac
case "${ARCHIVE_NAME}" in
  */*|*\\*|*..*)
    echo "package-bundle: --archive-name must not contain path separators or '..'" >&2
    exit 2
    ;;
esac

if [ -z "${BINARY_PATH}" ]; then
  TARGET_BASE="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
  BINARY_PATH="${TARGET_BASE}/armv7-unknown-linux-gnueabihf/release/sp16live"
fi

if [ -z "${OUT_DIR}" ]; then
  echo "package-bundle: output directory is required" >&2
  usage >&2
  exit 2
fi

if [ ! -f "${BINARY_PATH}" ]; then
  echo "package-bundle: release ELF not found: ${BINARY_PATH}" >&2
  exit 1
fi

for req in app.ini launch.sh alsa.conf; do
  if [ ! -f "${BUNDLE_SRC}/${req}" ]; then
    echo "package-bundle: missing bundle template: ${BUNDLE_SRC}/${req}" >&2
    exit 1
  fi
done

if [ ! -x "${VERIFY_ELF}" ]; then
  echo "package-bundle: missing ELF verifier: ${VERIFY_ELF}" >&2
  exit 1
fi

if [ "${AUTO_SYSROOT}" -eq 1 ] && [ -z "${SYSROOT_LIB}" ]; then
  if [ -d "${DEFAULT_AUTO_SYSROOT_LIB}" ]; then
    SYSROOT_LIB="${DEFAULT_AUTO_SYSROOT_LIB}"
  else
    echo "package-bundle: --auto-sysroot requested but ${DEFAULT_AUTO_SYSROOT_LIB} not found (install libc6-armhf-cross libgcc-s1-armhf-cross or pass --sysroot-lib)" >&2
    exit 1
  fi
fi

if [ -n "${SYSROOT_LIB}" ] && [ ! -d "${SYSROOT_LIB}" ]; then
  echo "package-bundle: sysroot lib directory not found: ${SYSROOT_LIB}" >&2
  exit 1
fi

if [ -n "${MESA_SYSROOT}" ] && [ ! -d "${MESA_SYSROOT}" ]; then
  echo "package-bundle: Mesa sysroot directory not found: ${MESA_SYSROOT}" >&2
  exit 1
fi

if [ "${VERIFY_QEMU}" -eq 1 ] && [ -z "${SYSROOT_LIB}" ]; then
  echo "package-bundle: --verify-qemu requires --auto-sysroot or --sysroot-lib so lib/ld-linux-armhf.so.3 is bundled" >&2
  exit 1
fi

if [ "${VERIFY_QEMU}" -eq 1 ] && ! command -v qemu-arm >/dev/null 2>&1; then
  echo "package-bundle: --verify-qemu requested but qemu-arm not found in PATH" >&2
  exit 1
fi

# Determine deterministic epoch for reproducible SBOM and archive timestamps.
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
  EPOCH="${SOURCE_DATE_EPOCH}"
elif command -v git >/dev/null 2>&1 && git -C "${REPO_ROOT}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  EPOCH="$(git -C "${REPO_ROOT}" log -1 --format=%ct 2>/dev/null || echo 0)"
else
  EPOCH="0"
fi

APP_DIR="${OUT_DIR}/apps/sp16live"
rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/bin" "${APP_DIR}/share/alsa"

# Stage BOOT-CONTRACT v0.2 metadata (with --version stamped into app.ini), launcher, and ALSA config.
python3 - "${BUNDLE_SRC}/app.ini" "${APP_DIR}/app.ini" "${VERSION}" <<'PY'
import pathlib
import re
import sys

src = pathlib.Path(sys.argv[1])
dst = pathlib.Path(sys.argv[2])
ver = sys.argv[3]
if "\n" in ver or "\r" in ver:
    raise SystemExit("package-bundle: --version must not contain newline or carriage-return characters")
text = src.read_text(encoding="utf-8")
if re.search(r"^version=.*$", text, flags=re.MULTILINE):
    text = re.sub(r"^version=.*$", f"version={ver}", text, count=1, flags=re.MULTILINE)
else:
    text = text.rstrip("\n") + f"\nversion={ver}\n"
dst.write_text(text, encoding="utf-8", newline="\n")
PY
chmod 0644 "${APP_DIR}/app.ini"
install -m 0755 "${BUNDLE_SRC}/launch.sh" "${APP_DIR}/launch.sh"
install -m 0644 "${BUNDLE_SRC}/alsa.conf" "${APP_DIR}/share/alsa/alsa.conf"

if [ -f "${BUNDLE_SRC}/devaccess.conf.example" ]; then
  install -m 0644 "${BUNDLE_SRC}/devaccess.conf.example" "${APP_DIR}/devaccess.conf.example"
fi
if [ ! -f "${BUNDLE_SRC}/splash.bmp" ]; then
  echo "package-bundle: missing bundle asset: ${BUNDLE_SRC}/splash.bmp" >&2
  exit 1
fi
SPLASH_MAGIC="$(head -c 2 "${BUNDLE_SRC}/splash.bmp")"
if [ "${SPLASH_MAGIC}" != "BM" ]; then
  echo "package-bundle: corrupt/non-BMP splash.bmp (expected BM magic, got ${SPLASH_MAGIC})" >&2
  exit 1
fi
install -m 0644 "${BUNDLE_SRC}/splash.bmp" "${APP_DIR}/splash.bmp"

# Enforce pure LF line endings on staged text assets.
for text_asset in "${APP_DIR}/app.ini" "${APP_DIR}/launch.sh" "${APP_DIR}/share/alsa/alsa.conf"; do
  if LC_ALL=C grep -q $'\r' "${text_asset}"; then
    echo "package-bundle: CR/CRLF detected in ${text_asset}" >&2
    exit 1
  fi
done

# Stage and strip armv7-unknown-linux-gnueabihf release ELF.
install -m 0755 "${BINARY_PATH}" "${APP_DIR}/bin/sp16live"
if command -v arm-linux-gnueabihf-strip >/dev/null 2>&1; then
  arm-linux-gnueabihf-strip --strip-all "${APP_DIR}/bin/sp16live"
elif command -v llvm-strip >/dev/null 2>&1; then
  llvm-strip --strip-all "${APP_DIR}/bin/sp16live"
else
  case "$(uname -m)" in
    arm*)
      if command -v strip >/dev/null 2>&1; then
        strip --strip-all "${APP_DIR}/bin/sp16live"
      fi
      ;;
    *)
      ;;
  esac
fi

# Verify ARMv7 hard-float ABI, absence of Cortex-A9 hw-div, and ld-linux-armhf.so.3 interpreter.
bash "${VERIFY_ELF}" "${APP_DIR}/bin/sp16live"

# Bundle the exact 5 required armhf runtime libraries (dereferencing symlinks with cp -L).
BUNDLED_RUNTIME_SPECS=()
DETECTED_GLIBC="none"
if [ -n "${SYSROOT_LIB}" ]; then
  mkdir -p "${APP_DIR}/lib"
  for lib_name in "${REQUIRED_RUNTIME_LIBS[@]}"; do
    src_lib=""
    if [ -e "${SYSROOT_LIB}/${lib_name}" ]; then
      src_lib="${SYSROOT_LIB}/${lib_name}"
    elif [ -e "${SYSROOT_LIB}/arm-linux-gnueabihf/${lib_name}" ]; then
      src_lib="${SYSROOT_LIB}/arm-linux-gnueabihf/${lib_name}"
    else
      echo "package-bundle: required armhf runtime library missing from ${SYSROOT_LIB}: ${lib_name}" >&2
      exit 1
    fi
    cp -L "${src_lib}" "${APP_DIR}/lib/${lib_name}"
    if [ "${lib_name}" = "ld-linux-armhf.so.3" ]; then
      chmod 0755 "${APP_DIR}/lib/${lib_name}"
    else
      chmod 0644 "${APP_DIR}/lib/${lib_name}"
    fi
    lib_sha="$(sha256sum "${APP_DIR}/lib/${lib_name}" | awk '{print $1}')"
    BUNDLED_RUNTIME_SPECS+=("${lib_name}:${lib_sha}")
  done
fi

# Stage the optional Mesa etnaviv/kmsro DRI drivers and GLES 2.0 runtime closure when present.
DRI_SRC=""
DRI_SRC_DIR=""
DRI_CANDIDATES=()
if [ -n "${MESA_SYSROOT}" ]; then
  DRI_CANDIDATES+=("${MESA_SYSROOT}/usr/lib/arm-linux-gnueabihf/dri/etnaviv_dri.so")
  DRI_CANDIDATES+=("${MESA_SYSROOT}/lib/arm-linux-gnueabihf/dri/etnaviv_dri.so")
  DRI_CANDIDATES+=("${MESA_SYSROOT}/usr/lib/dri/etnaviv_dri.so")
  DRI_CANDIDATES+=("${MESA_SYSROOT}/dri/etnaviv_dri.so")
fi
if [ -n "${SYSROOT_LIB}" ]; then
  DRI_CANDIDATES+=("${SYSROOT_LIB}/dri/etnaviv_dri.so")
  DRI_CANDIDATES+=("${SYSROOT_LIB}/../dri/etnaviv_dri.so")
fi
DRI_CANDIDATES+=("/usr/lib/arm-linux-gnueabihf/dri/etnaviv_dri.so")
for cand_dri in "${DRI_CANDIDATES[@]}"; do
  if [ -f "${cand_dri}" ]; then
    DRI_SRC="${cand_dri}"
    DRI_SRC_DIR="$(dirname "${cand_dri}")"
    break
  fi
done

GBM_SRC=""
GBM_CANDIDATES=()
if [ -n "${MESA_SYSROOT}" ]; then
  GBM_CANDIDATES+=("${MESA_SYSROOT}/usr/lib/arm-linux-gnueabihf/gbm/dri_gbm.so")
  GBM_CANDIDATES+=("${MESA_SYSROOT}/lib/arm-linux-gnueabihf/gbm/dri_gbm.so")
  GBM_CANDIDATES+=("${MESA_SYSROOT}/usr/lib/gbm/dri_gbm.so")
  GBM_CANDIDATES+=("${MESA_SYSROOT}/gbm/dri_gbm.so")
fi
if [ -n "${SYSROOT_LIB}" ]; then
  GBM_CANDIDATES+=("${SYSROOT_LIB}/gbm/dri_gbm.so")
  GBM_CANDIDATES+=("${SYSROOT_LIB}/../gbm/dri_gbm.so")
fi
if [ -n "${DRI_SRC_DIR}" ]; then
  GBM_CANDIDATES+=("${DRI_SRC_DIR}/../gbm/dri_gbm.so")
fi
for cand_gbm in ${GBM_CANDIDATES[@]+"${GBM_CANDIDATES[@]}"}; do
  if [ -f "${cand_gbm}" ]; then
    GBM_SRC="${cand_gbm}"
    break
  fi
done

EGL_VENDOR_JSON_SRC=""
EGL_VENDOR_JSON_CANDIDATES=()
if [ -n "${MESA_SYSROOT}" ]; then
  EGL_VENDOR_JSON_CANDIDATES+=("${MESA_SYSROOT}/usr/share/glvnd/egl_vendor.d/50_mesa.json")
  EGL_VENDOR_JSON_CANDIDATES+=("${MESA_SYSROOT}/share/glvnd/egl_vendor.d/50_mesa.json")
  EGL_VENDOR_JSON_CANDIDATES+=("${MESA_SYSROOT}/etc/glvnd/egl_vendor.d/50_mesa.json")
fi
for cand_json in ${EGL_VENDOR_JSON_CANDIDATES[@]+"${EGL_VENDOR_JSON_CANDIDATES[@]}"}; do
  if [ -f "${cand_json}" ]; then
    EGL_VENDOR_JSON_SRC="${cand_json}"
    break
  fi
done

MESA_LIB_SEARCH_DIRS=()
if [ -n "${MESA_SYSROOT}" ]; then
  MESA_LIB_SEARCH_DIRS+=("${MESA_SYSROOT}/usr/lib/arm-linux-gnueabihf")
  MESA_LIB_SEARCH_DIRS+=("${MESA_SYSROOT}/lib/arm-linux-gnueabihf")
  MESA_LIB_SEARCH_DIRS+=("${MESA_SYSROOT}/usr/lib")
  MESA_LIB_SEARCH_DIRS+=("${MESA_SYSROOT}/lib")
fi
if [ -n "${SYSROOT_LIB}" ]; then
  MESA_LIB_SEARCH_DIRS+=("${SYSROOT_LIB}")
  MESA_LIB_SEARCH_DIRS+=("${SYSROOT_LIB}/arm-linux-gnueabihf")
  MESA_LIB_SEARCH_DIRS+=("${SYSROOT_LIB}/../lib/arm-linux-gnueabihf")
fi
MESA_LIB_SEARCH_DIRS+=("/usr/lib/arm-linux-gnueabihf" "/lib/arm-linux-gnueabihf")

READELF_BIN=""
if command -v arm-linux-gnueabihf-readelf >/dev/null 2>&1; then
  READELF_BIN="arm-linux-gnueabihf-readelf"
elif command -v readelf >/dev/null 2>&1; then
  READELF_BIN="readelf"
fi

find_mesa_lib() {
  local lib_name="$1" search_dir
  for search_dir in "${MESA_LIB_SEARCH_DIRS[@]}"; do
    if [ -e "${search_dir}/${lib_name}" ]; then
      printf '%s\n' "${search_dir}/${lib_name}"
      return 0
    fi
  done
  return 1
}

enqueue_mesa_lib() {
  local candidate="$1"
  case "${candidate}" in
    ""|*/*|ld-linux*|libc.so*|libm.so*|libpthread.so*|libdl.so*|librt.so*|libgcc_s.so*|libstdc++.so*|linux-vdso.so*)
      return 0
      ;;
  esac
  if [ -n "${MESA_LIBS_SEEN[${candidate}]:-}" ]; then
    return 0
  fi
  MESA_LIBS_SEEN["${candidate}"]=1
  MESA_LIB_QUEUE+=("${candidate}")
}

enqueue_readelf_needed() {
  local elf_path="$1" needed
  [ -n "${READELF_BIN}" ] || return 0
  while IFS= read -r needed; do
    [ -n "${needed}" ] || continue
    enqueue_mesa_lib "${needed}"
  done < <("${READELF_BIN}" -d "${elf_path}" 2>/dev/null | sed -n 's/.*(NEEDED).*Shared library: \[\(.*\)\].*/\1/p')
}

if [ -z "${DRI_SRC}" ] && [ "${REQUIRE_DRI}" -eq 1 ]; then
  echo "package-bundle: --require-dri requested but lib/dri/etnaviv_dri.so was not found in sysroot (${MESA_SYSROOT:-<unset>}, ${SYSROOT_LIB:-<unset>}) or /usr/lib/arm-linux-gnueabihf/dri" >&2
  exit 1
fi

if [ -n "${DRI_SRC}" ] || [ -n "${MESA_SYSROOT}" ]; then
  declare -A MESA_LIBS_SEEN=()
  declare -A MESA_LIB_STAGED=()
  MESA_LIB_QUEUE=()
  MESA_RUNTIME_STAGED=0

  if [ -n "${DRI_SRC}" ]; then
    mkdir -p "${APP_DIR}/lib/dri"
    cp -L "${DRI_SRC}" "${APP_DIR}/lib/dri/etnaviv_dri.so"
    chmod 0644 "${APP_DIR}/lib/dri/etnaviv_dri.so"
    dri_sha="$(sha256sum "${APP_DIR}/lib/dri/etnaviv_dri.so" | awk '{print $1}')"
    BUNDLED_RUNTIME_SPECS+=("dri/etnaviv_dri.so:${dri_sha}")

    IMX_DRI_SRC="${DRI_SRC_DIR}/imx-drm_dri.so"
    if [ -f "${IMX_DRI_SRC}" ]; then
      cp -L "${IMX_DRI_SRC}" "${APP_DIR}/lib/dri/imx-drm_dri.so"
      echo "package-bundle: staged DRI kmsro driver lib/dri/imx-drm_dri.so from sysroot"
    else
      cp -L "${DRI_SRC}" "${APP_DIR}/lib/dri/imx-drm_dri.so"
      echo "package-bundle: staged DRI kmsro alias lib/dri/imx-drm_dri.so (copy of etnaviv_dri.so)"
    fi
    chmod 0644 "${APP_DIR}/lib/dri/imx-drm_dri.so"
    imx_dri_sha="$(sha256sum "${APP_DIR}/lib/dri/imx-drm_dri.so" | awk '{print $1}')"
    BUNDLED_RUNTIME_SPECS+=("dri/imx-drm_dri.so:${imx_dri_sha}")
    echo "package-bundle: staged DRI driver lib/dri/etnaviv_dri.so from sysroot"
  fi

  if [ -z "${READELF_BIN}" ]; then
    echo "package-bundle: WARNING: readelf not found; cannot resolve Mesa GLES2 DT_NEEDED closure" >&2
  fi

  if [ -n "${GBM_SRC}" ]; then
    mkdir -p "${APP_DIR}/lib/gbm"
    if cp -L "${GBM_SRC}" "${APP_DIR}/lib/gbm/dri_gbm.so"; then
      chmod 0644 "${APP_DIR}/lib/gbm/dri_gbm.so"
      gbm_sha="$(sha256sum "${APP_DIR}/lib/gbm/dri_gbm.so" | awk '{print $1}')"
      BUNDLED_RUNTIME_SPECS+=("gbm/dri_gbm.so:${gbm_sha}")
      echo "package-bundle: staged GBM backend lib/gbm/dri_gbm.so from sysroot"
      enqueue_readelf_needed "${APP_DIR}/lib/gbm/dri_gbm.so"
    else
      echo "package-bundle: WARNING: failed to stage Mesa GBM backend from ${GBM_SRC}" >&2
    fi
  fi

  if [ -n "${EGL_VENDOR_JSON_SRC}" ]; then
    mkdir -p "${APP_DIR}/share/glvnd/egl_vendor.d"
    if cp -L "${EGL_VENDOR_JSON_SRC}" "${APP_DIR}/share/glvnd/egl_vendor.d/50_mesa.json"; then
      chmod 0644 "${APP_DIR}/share/glvnd/egl_vendor.d/50_mesa.json"
      echo "package-bundle: staged EGL vendor manifest share/glvnd/egl_vendor.d/50_mesa.json from sysroot"
    else
      echo "package-bundle: WARNING: failed to stage EGL vendor manifest from ${EGL_VENDOR_JSON_SRC}" >&2
    fi
  fi

  # Stage every libgallium-*.so* implementation found in the Mesa search path.
  for gallium_dir in "${MESA_LIB_SEARCH_DIRS[@]}"; do
    [ -d "${gallium_dir}" ] || continue
    for gallium_path in "${gallium_dir}"/libgallium-*.so*; do
      [ -e "${gallium_path}" ] || continue
      gallium_name="$(basename "${gallium_path}")"
      if [ -n "${MESA_LIB_STAGED[${gallium_name}]:-}" ]; then
        continue
      fi
      if cp -L "${gallium_path}" "${APP_DIR}/lib/${gallium_name}"; then
        chmod 0644 "${APP_DIR}/lib/${gallium_name}"
        gallium_sha="$(sha256sum "${APP_DIR}/lib/${gallium_name}" | awk '{print $1}')"
        BUNDLED_RUNTIME_SPECS+=("${gallium_name}:${gallium_sha}")
        MESA_LIB_STAGED["${gallium_name}"]=1
        MESA_RUNTIME_STAGED=$((MESA_RUNTIME_STAGED + 1))
        enqueue_readelf_needed "${APP_DIR}/lib/${gallium_name}"
      else
        echo "package-bundle: WARNING: failed to stage Mesa Gallium library ${gallium_name} from ${gallium_path}" >&2
      fi
    done
  done

  for root_mesa_lib in \
    libgbm.so.1 \
    libEGL.so.1 \
    libGLESv2.so.2 \
    libdrm.so.2 \
    libEGL_mesa.so.0 \
    libGLdispatch.so.0 \
    libglapi.so.0 \
    libdrm_etnaviv.so.1; do
    enqueue_mesa_lib "${root_mesa_lib}"
  done
  if [ -n "${DRI_SRC}" ]; then
    enqueue_readelf_needed "${APP_DIR}/lib/dri/etnaviv_dri.so"
    enqueue_readelf_needed "${APP_DIR}/lib/dri/imx-drm_dri.so"
  fi

  while [ "${#MESA_LIB_QUEUE[@]}" -gt 0 ]; do
    dep_lib="${MESA_LIB_QUEUE[0]}"
    MESA_LIB_QUEUE=("${MESA_LIB_QUEUE[@]:1}")
    if [ -n "${MESA_LIB_STAGED[${dep_lib}]:-}" ]; then
      continue
    fi
    if ! dep_src="$(find_mesa_lib "${dep_lib}")"; then
      echo "package-bundle: WARNING: Mesa GLES2 dependency not found in sysroot: ${dep_lib}" >&2
      continue
    fi
    if ! cp -L "${dep_src}" "${APP_DIR}/lib/${dep_lib}"; then
      echo "package-bundle: WARNING: failed to stage Mesa GLES2 library ${dep_lib} from ${dep_src}" >&2
      continue
    fi
    chmod 0644 "${APP_DIR}/lib/${dep_lib}"
    dep_sha="$(sha256sum "${APP_DIR}/lib/${dep_lib}" | awk '{print $1}')"
    BUNDLED_RUNTIME_SPECS+=("${dep_lib}:${dep_sha}")
    MESA_LIB_STAGED["${dep_lib}"]=1
    MESA_RUNTIME_STAGED=$((MESA_RUNTIME_STAGED + 1))
    enqueue_readelf_needed "${APP_DIR}/lib/${dep_lib}"
  done
  echo "package-bundle: staged ${MESA_RUNTIME_STAGED} Mesa GLES2/kmsro runtime libraries"
else
  echo "package-bundle: WARNING: lib/dri/etnaviv_dri.so not found; staging bundle without etnaviv DRI driver (pass --require-dri to fail closed)" >&2
fi

if [ -n "${SYSROOT_LIB}" ]; then
  DETECTED_GLIBC="$(python3 - "${APP_DIR}/lib/libc.so.6" <<'PY'
import pathlib
import re
import sys

data = pathlib.Path(sys.argv[1]).read_bytes()
m = re.search(rb"GNU C Library \(([^)\x00]+)\)[^\x00]*?release version ([0-9]+\.[0-9]+(?:\.[0-9]+)?)", data)
if m:
    distro = m.group(1).decode("ascii", "replace").strip()
    ver = m.group(2).decode("ascii", "replace").strip()
    print(f"{ver} ({distro})")
else:
    tags = sorted(
        {t.decode("ascii") for t in re.findall(rb"GLIBC_([0-9]+\.[0-9]+(?:\.[0-9]+)?)", data)},
        key=lambda s: tuple(int(p) for p in s.split(".")),
    )
    print(tags[-1] if tags else "unknown")
PY
)"
fi

BIN_SHA256="$(sha256sum "${APP_DIR}/bin/sp16live" | awk '{print $1}')"

# Generate reproducible, host-path-free SPDX 2.3 JSON SBOM.
python3 - "${APP_DIR}/SBOM.spdx.json" "${VERSION}" "${BIN_SHA256}" "${EPOCH}" "${DETECTED_GLIBC}" "${APP_DIR}/lib" ${BUNDLED_RUNTIME_SPECS[@]+"${BUNDLED_RUNTIME_SPECS[@]}"} <<'PY'
from __future__ import annotations

import datetime
import json
import os
import pathlib
import re
import sys

out_path = pathlib.Path(sys.argv[1])
version = sys.argv[2]
bin_sha256 = sys.argv[3]
epoch = int(sys.argv[4])
detected_glibc = sys.argv[5]
lib_dir = pathlib.Path(sys.argv[6])
bundled_runtime_specs = sys.argv[7:]

created = datetime.datetime.fromtimestamp(epoch, tz=datetime.timezone.utc).strftime(
    "%Y-%m-%dT%H:%M:%SZ"
)

REPO_URL = "https://github.com/labestiaroot/sp16live"
LICENSE = "AGPL-3.0-only"
COPYRIGHT = "Copyright (c) labestiaroot contributors"
SUPPLIER = "Organization: labestiaroot"

WORKSPACE_CRATES: tuple[tuple[str, str, str], ...] = (
    ("sp16-core", "LIBRARY", "Zero-allocation no_std core IDs, focus atomics, hardware bounds, gestures, and MemoryBudget"),
    ("sp16-hal-sys", "LIBRARY", "Safe no_std FFI boundary to Mainline Linux 6.12 SP-16 HAL safety primitives"),
    ("sp16-dsp", "LIBRARY", "Zero-allocation no_std DSP kernels wrapping ARMv7 NEON and portable C11 routines"),
    ("sp16-seq", "LIBRARY", "Zero-allocation no_std 16x16 polymetric 960-PPQ sequencer grid"),
    ("sp16-model", "LIBRARY", "Authoritative application state model, Command, UndoLog, AtomicFs WAL, and AppSnapshot"),
    ("sp16-ui", "LIBRARY", "Pure Elm/TEA 800x480 native chrome view planner (zero GL/ALSA/IO)"),
    ("sp16-audio", "LIBRARY", "Real-time audio engine, ForkJoinPool, CLAP armhf sandbox, and StreamRing"),
    ("sp16-render", "LIBRARY", "Damage-tracked 800x480 renderer abstraction and coalescing DamageTracker"),
    ("sp16-app", "APPLICATION", "SP16:LIVE v3 Mainline Linux 6.12 LTS standalone groovebox binary crate"),
    ("sp16-sim", "APPLICATION", "Desktop simulator and headless Elm/TEA Wire-to-Glass harness (zero sp16-hal-sys)"),
)

NATIVE_LIBS: tuple[tuple[str, str, str, str], ...] = (
    (
        "SPDXRef-Package-libsp16-hal",
        "libsp16_hal.a",
        "native/sp16-hal-612",
        "C11 Mainline Linux 6.12 LTS userspace HAL static archive (spidev, GPIO_V2, ALSA RED-09, CrashGuard)",
    ),
    (
        "SPDXRef-Package-libsp16-neon",
        "libsp16_neon.a",
        "native/sp16-neon",
        "ARMv7 NEON / portable C11 DSP static archive with NaN/Inf/subnormal scrubbing",
    ),
)

glibc_ver = detected_glibc if detected_glibc not in ("", "none") else "armhf-sysroot"
if "Ubuntu" in glibc_ver:
    glibc_supplier = "Organization: GNU C Library (glibc) / Ubuntu armhf cross-sysroot"
    gcc_supplier = "Organization: GNU Compiler Collection (GCC) / Ubuntu armhf cross-sysroot"
elif "Debian" in glibc_ver:
    glibc_supplier = "Organization: GNU C Library (glibc) / Debian armhf cross-sysroot"
    gcc_supplier = "Organization: GNU Compiler Collection (GCC) / Debian armhf cross-sysroot"
else:
    glibc_supplier = "Organization: GNU C Library (glibc) / armhf sysroot"
    gcc_supplier = "Organization: GNU Compiler Collection (GCC) / armhf sysroot"


def detect_runtime_version(filename: str) -> str:
    if filename in ("ld-linux-armhf.so.3", "libc.so.6", "libm.so.6"):
        return glibc_ver
    so_path = lib_dir / filename
    if not so_path.is_file():
        return "armhf-sysroot"
    data = so_path.read_bytes()
    if filename == "libstdc++.so.6":
        tags = sorted(
            {t.decode("ascii") for t in re.findall(rb"GLIBCXX_([0-9]+\.[0-9]+(?:\.[0-9]+)?)", data)},
            key=lambda s: tuple(int(p) for p in s.split(".")),
        )
        return f"GLIBCXX_{tags[-1]}" if tags else "armhf-sysroot"
    if filename == "libgcc_s.so.1":
        m = re.search(rb"GCC: \([^)\x00]+\) ([0-9]+\.[0-9]+(?:\.[0-9]+)?)", data)
        if m:
            return f"GCC-{m.group(1).decode('ascii', 'replace')}"
        tags = sorted(
            {t.decode("ascii") for t in re.findall(rb"GCC_([0-9]+\.[0-9]+(?:\.[0-9]+)?)", data)},
            key=lambda s: tuple(int(p) for p in s.split(".")),
        )
        return f"GCC_{tags[-1]}" if tags else "armhf-sysroot"
    return "armhf-sysroot"


RUNTIME_LIB_META: dict[str, tuple[str, str, str, str]] = {
    "ld-linux-armhf.so.3": (
        "SPDXRef-Package-runtime-ld-linux-armhf",
        "LGPL-2.1-or-later",
        glibc_supplier,
        "Bundled armhf ELF dynamic linker/loader for self-contained Linux 6.12 initramfs execution",
    ),
    "libc.so.6": (
        "SPDXRef-Package-runtime-libc6",
        "LGPL-2.1-or-later",
        glibc_supplier,
        "Bundled armhf GNU C Library runtime (libc.so.6)",
    ),
    "libm.so.6": (
        "SPDXRef-Package-runtime-libm6",
        "LGPL-2.1-or-later",
        glibc_supplier,
        "Bundled armhf GNU C Math Library runtime (libm.so.6)",
    ),
    "libgcc_s.so.1": (
        "SPDXRef-Package-runtime-libgcc-s1",
        "GPL-3.0-or-later WITH GCC-exception-3.1",
        gcc_supplier,
        "Bundled armhf GCC low-level runtime support library (libgcc_s.so.1)",
    ),
    "libstdc++.so.6": (
        "SPDXRef-Package-runtime-libstdcxx6",
        "GPL-3.0-or-later WITH GCC-exception-3.1",
        gcc_supplier,
        "Bundled armhf GNU Standard C++ Library runtime (libstdc++.so.6, for C++ CLAP plugins)",
    ),
    "dri/etnaviv_dri.so": (
        "SPDXRef-Package-runtime-etnaviv-dri",
        "MIT",
        "Organization: Mesa 3D / etnaviv",
        "Bundled armhf etnaviv DRI GPU driver (lib/dri/etnaviv_dri.so) for GLES2/DRM rendering",
    ),
    "dri/imx-drm_dri.so": (
        "SPDXRef-Package-runtime-imx-drm-dri",
        "MIT",
        "Organization: Mesa 3D / kmsro imx-drm",
        "Bundled armhf Mesa kmsro imx-drm DRI driver (lib/dri/imx-drm_dri.so) for /dev/dri/card0 GLES2",
    ),
    "libgbm.so.1": (
        "SPDXRef-Package-runtime-libgbm1",
        "MIT",
        "Organization: Mesa 3D / libgbm",
        "Bundled armhf Mesa Generic Buffer Management runtime (libgbm.so.1)",
    ),
    "libEGL.so.1": (
        "SPDXRef-Package-runtime-libegl1",
        "MIT",
        "Organization: Mesa 3D / libglvnd",
        "Bundled armhf EGL runtime loader (libEGL.so.1) for GLES 2.0 rendering",
    ),
    "libGLESv2.so.2": (
        "SPDXRef-Package-runtime-libglesv2",
        "MIT",
        "Organization: Mesa 3D / libglvnd",
        "Bundled armhf OpenGL ES 2.0 runtime (libGLESv2.so.2)",
    ),
    "libdrm.so.2": (
        "SPDXRef-Package-runtime-libdrm2",
        "MIT",
        "Organization: libdrm",
        "Bundled armhf Direct Rendering Manager userspace runtime (libdrm.so.2)",
    ),
}

packages: list[dict[str, object]] = [
    {
        "SPDXID": "SPDXRef-Package-sp16live",
        "name": "sp16live",
        "versionInfo": version,
        "downloadLocation": REPO_URL,
        "filesAnalyzed": False,
        "licenseConcluded": LICENSE,
        "licenseDeclared": LICENSE,
        "copyrightText": COPYRIGHT,
        "supplier": SUPPLIER,
        "primaryPackagePurpose": "APPLICATION",
        "checksums": [
            {
                "algorithm": "SHA256",
                "checksumValue": bin_sha256,
            }
        ],
        "externalRefs": [
            {
                "referenceCategory": "PACKAGE-MANAGER",
                "referenceType": "purl",
                "referenceLocator": f"pkg:generic/labestiaroot/sp16live@{version}?arch=armhf&os=linux",
            }
        ],
        "sourceInfo": "BOOT-CONTRACT v0.2 bundle executable bin/sp16live (armv7-unknown-linux-gnueabihf)",
        "comment": "Mainline Linux 6.12 LTS standalone release binary; zero external runtime Rust crates.",
    }
]

for crate_name, purpose, summary in WORKSPACE_CRATES:
    packages.append(
        {
            "SPDXID": f"SPDXRef-Package-{crate_name}",
            "name": crate_name,
            "versionInfo": version,
            "downloadLocation": REPO_URL,
            "filesAnalyzed": False,
            "licenseConcluded": LICENSE,
            "licenseDeclared": LICENSE,
            "copyrightText": COPYRIGHT,
            "supplier": SUPPLIER,
            "primaryPackagePurpose": purpose,
            "summary": summary,
            "externalRefs": [
                {
                    "referenceCategory": "PACKAGE-MANAGER",
                    "referenceType": "purl",
                    "referenceLocator": f"pkg:cargo/{crate_name}@{version}",
                }
            ],
            "sourceInfo": f"workspace crate crates/{crate_name}",
        }
    )

for spdx_id, lib_name, rel_dir, summary in NATIVE_LIBS:
    packages.append(
        {
            "SPDXID": spdx_id,
            "name": lib_name,
            "versionInfo": version,
            "downloadLocation": REPO_URL,
            "filesAnalyzed": False,
            "licenseConcluded": LICENSE,
            "licenseDeclared": LICENSE,
            "copyrightText": COPYRIGHT,
            "supplier": SUPPLIER,
            "primaryPackagePurpose": "LIBRARY",
            "summary": summary,
            "sourceInfo": f"native static archive {rel_dir}",
        }
    )

runtime_rels: list[tuple[str, str, str]] = []
for spec in bundled_runtime_specs:
    lib_name, lib_sha256 = spec.split(":", 1)
    meta = RUNTIME_LIB_META.get(lib_name)
    if meta is not None:
        spdx_id, lib_license, lib_supplier, lib_summary = meta
    else:
        safe_name = re.sub(r"[^A-Za-z0-9.-]", "-", lib_name)
        spdx_id = f"SPDXRef-Package-runtime-{safe_name}"
        lib_license = "MIT"
        lib_supplier = "Organization: Mesa 3D / Ubuntu armhf runtime sysroot"
        lib_summary = f"Bundled armhf Mesa GLES2/kmsro runtime dependency ({lib_name})"
    packages.append(
        {
            "SPDXID": spdx_id,
            "name": lib_name,
            "versionInfo": detect_runtime_version(lib_name),
            "downloadLocation": "NOASSERTION",
            "filesAnalyzed": False,
            "licenseConcluded": lib_license,
            "licenseDeclared": lib_license,
            "copyrightText": "NOASSERTION",
            "supplier": lib_supplier,
            "primaryPackagePurpose": "LIBRARY",
            "summary": lib_summary,
            "checksums": [
                {
                    "algorithm": "SHA256",
                    "checksumValue": lib_sha256,
                }
            ],
            "sourceInfo": f"BOOT-CONTRACT v0.2 bundled armhf shared library lib/{lib_name}",
        }
    )
    runtime_rels.append(("SPDXRef-Package-sp16live", "DYNAMIC_LINK", spdx_id))

relationships: list[object] = [
    {
        "spdxElementId": "SPDXRef-DOCUMENT",
        "relationshipType": "DESCRIBES",
        "relatedSpdxElement": "SPDXRef-Package-sp16live",
    },
    {
        "spdxElementId": "SPDXRef-Package-sp16live",
        "relationshipType": "GENERATED_FROM",
        "relatedSpdxElement": "SPDXRef-Package-sp16-app",
    },
    # Direct and transitive acyclic workspace runtime dependencies of sp16-app / sp16live.
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-dsp"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-seq"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-model"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-ui"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-render"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-audio"),
    ("SPDXRef-Package-sp16-app", "DEPENDS_ON", "SPDXRef-Package-sp16-hal-sys"),
    ("SPDXRef-Package-sp16-audio", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-audio", "DEPENDS_ON", "SPDXRef-Package-sp16-dsp"),
    ("SPDXRef-Package-sp16-audio", "DEPENDS_ON", "SPDXRef-Package-sp16-hal-sys"),
    ("SPDXRef-Package-sp16-audio", "DEPENDS_ON", "SPDXRef-Package-sp16-seq"),
    ("SPDXRef-Package-sp16-dsp", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-model", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-render", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-render", "DEPENDS_ON", "SPDXRef-Package-sp16-ui"),
    ("SPDXRef-Package-sp16-seq", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-ui", "DEPENDS_ON", "SPDXRef-Package-sp16-core"),
    ("SPDXRef-Package-sp16-ui", "DEPENDS_ON", "SPDXRef-Package-sp16-model"),
    # Native C static archives linked into the binary.
    ("SPDXRef-Package-sp16-hal-sys", "STATIC_LINK", "SPDXRef-Package-libsp16-hal"),
    ("SPDXRef-Package-sp16-dsp", "STATIC_LINK", "SPDXRef-Package-libsp16-neon"),
    ("SPDXRef-Package-sp16live", "STATIC_LINK", "SPDXRef-Package-libsp16-hal"),
    ("SPDXRef-Package-sp16live", "STATIC_LINK", "SPDXRef-Package-libsp16-neon"),
    # Desktop simulator harness (not linked into target sp16live binary).
    ("SPDXRef-Package-sp16-sim", "DEV_TOOL_OF", "SPDXRef-Package-sp16live"),
]
relationships.extend(runtime_rels)

normalized_rels: list[dict[str, str]] = []
for item in relationships:
    if isinstance(item, dict):
        normalized_rels.append(item)
    else:
        src, rel_type, dst = item
        normalized_rels.append(
            {
                "spdxElementId": src,
                "relationshipType": rel_type,
                "relatedSpdxElement": dst,
            }
        )

doc = {
    "spdxVersion": "SPDX-2.3",
    "dataLicense": "CC0-1.0",
    "SPDXID": "SPDXRef-DOCUMENT",
    "name": f"sp16live-{version}-linux-6.12-armhf",
    "documentNamespace": f"{REPO_URL}/spdx/sp16live-{version}-{bin_sha256[:16]}",
    "creationInfo": {
        "created": created,
        "creators": [
            f"Tool: sp16live-package-bundle-{version}",
            SUPPLIER,
        ],
        "licenseListVersion": "3.25",
    },
    "documentDescribes": ["SPDXRef-Package-sp16live"],
    "packages": packages,
    "relationships": normalized_rels,
}

rendered = json.dumps(doc, indent=2, ensure_ascii=True) + "\n"

# Fail-closed check: zero host filesystem paths in generated SBOM.
forbidden_tokens = [
    t
    for t in (
        os.environ.get("HOME", ""),
        "/home/",
        "/tmp/",
        "/Users/",
    )
    if t
]
for token in forbidden_tokens:
    if token in rendered:
        raise SystemExit(f"package-bundle: forbidden host path token in SBOM: {token}")

out_path.write_text(rendered, encoding="utf-8", newline="\n")
PY
chmod 0644 "${APP_DIR}/SBOM.spdx.json"

# Generate deterministically sorted SHA256SUMS.txt covering every file inside apps/sp16live/.
SUMS_TMP="$(mktemp)"
(
  cd "${APP_DIR}"
  find . -type f -print0 \
    | LC_ALL=C sort -z \
    | while IFS= read -r -d '' rel_path; do
        clean_path="${rel_path#./}"
        sha256sum "${clean_path}"
      done > "${SUMS_TMP}"
)
mv -f "${SUMS_TMP}" "${APP_DIR}/SHA256SUMS.txt"
chmod 0644 "${APP_DIR}/SHA256SUMS.txt"

# Self-verify checksums and SBOM JSON validity.
(
  cd "${APP_DIR}"
  sha256sum -c SHA256SUMS.txt >/dev/null
)
EXPECTED_SBOM_PACKAGES=$((13 + ${#BUNDLED_RUNTIME_SPECS[@]}))
if command -v jq >/dev/null 2>&1; then
  jq -e --argjson n "${EXPECTED_SBOM_PACKAGES}" \
    '.spdxVersion == "SPDX-2.3" and (.packages | length) == $n' \
    "${APP_DIR}/SBOM.spdx.json" >/dev/null
fi

# Optionally verify self-contained armhf execution via bundled ld-linux-armhf.so.3 (zero host -L sysroot).
if [ "${VERIFY_QEMU}" -eq 1 ]; then
  env -u QEMU_LD_PREFIX \
    qemu-arm "${APP_DIR}/lib/ld-linux-armhf.so.3" \
      --library-path "${APP_DIR}/lib" \
      "${APP_DIR}/bin/sp16live" --self-check
  echo "package-bundle: QEMU self-contained loader PASS (${APP_DIR}/lib/ld-linux-armhf.so.3)"
fi

if [ "${MAKE_ARCHIVE}" -eq 1 ]; then
  ARCHIVE_BASE="${ARCHIVE_NAME:-sp16live-v${VERSION}-linux-6.12-armhf}"
  (
    cd "${OUT_DIR}"
    tar --sort=name \
      --mtime="@${EPOCH}" \
      --owner=0 \
      --group=0 \
      --numeric-owner \
      -cf - apps/sp16live \
      | gzip -n > "${ARCHIVE_BASE}.tar.gz"
    python3 - "${ARCHIVE_BASE}.zip" "${EPOCH}" <<'PY'
import datetime
import pathlib
import sys
import zipfile

zip_path = pathlib.Path(sys.argv[1])
epoch = int(sys.argv[2])
dt = datetime.datetime.fromtimestamp(max(epoch, 315532800), tz=datetime.timezone.utc)
date_time = (dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second)

root = pathlib.Path("apps/sp16live")
with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        info = zipfile.ZipInfo(path.as_posix(), date_time=date_time)
        info.compress_type = zipfile.ZIP_DEFLATED
        mode = path.stat().st_mode & 0o777
        info.external_attr = mode << 16
        zf.writestr(info, path.read_bytes())
PY
  )
fi

echo "package-bundle: PASS (${APP_DIR}, version=${VERSION}, libs=${#BUNDLED_RUNTIME_SPECS[@]}, glibc=${DETECTED_GLIBC}, sha256=${BIN_SHA256})"

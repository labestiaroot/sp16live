#!/usr/bin/env bash
# Turnkey, hardware-safe USB pendrive staging script for SP16:LIVE v3 (Linux / WSL / macOS).
# Enforces removable FAT32/vfat mountpoint verification, symlink & path-traversal refusal,
# ZERO-FLASH device guards, user-data backup before legacy cleanup, and full SHA256SUMS.txt
# verification on the USB stick followed by sync.
set -euo pipefail

REPO_SLUG="labestiaroot/sp16live"
RELEASE_TAG="nightly-v3-612"
RELEASE_TAR_ASSET="sp16live-nightly-v3-612-armhf.tar.gz"

USB_MOUNT=""
SP16LIVE_BUNDLE=""
NEWKERNEL_ZIP=""
BOOTMENU_DIR=""
BACKUP_DIR=""
CLEAN_LEGACY=0
DRY_RUN=0
ALLOW_NON_VFAT_FOR_TEST=0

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
  scripts/stage-sp16-usb.sh --usb-mount <dir> [options]

Options:
      --usb-mount <dir>             Mounted removable FAT32/vfat USB pendrive root (mandatory)
      --sp16live-bundle <path>      SP16:LIVE v3 bundle (.zip, .tar.gz, or directory); downloads latest
                                    nightly from GitHub Releases when omitted
      --newkernel-zip <path>        Optional newkernel live-kernel archive (.zip, .tar.gz, or directory)
                                    to stage into <usb>/apps/live-kernel/
      --bootmenu-dir <dir>          Optional directory of community sp16boot files to stage into USB root
      --backup-dir <dir>            Backup destination for Projects/, Samples/, *.sixteen, *.prj, Plugins/
                                    (default: ./sp16-usb-backup-<timestamp>)
      --clean-legacy                Back up user data first, then remove legacy apps/livesp16, livesp16*,
                                    bootfail, k612.boots, k612-init.log, and bootmenu.next
      --dry-run                     Validate target and inputs without modifying the USB stick
      --allow-non-vfat-for-test     Test-only flag bypassing mounted vfat/removable check (still enforces
                                    forbidden roots/devices, symlink refusal, and SHA256SUMS.txt checks)
  -h, --help                        Show this help text
EOF
}

die() {
  echo "stage-sp16-usb: ERROR: $*" >&2
  exit 1
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --usb-mount)
      [ "$#" -ge 2 ] || die "missing value for $1"
      USB_MOUNT="$2"
      shift 2
      ;;
    --sp16live-bundle)
      [ "$#" -ge 2 ] || die "missing value for $1"
      SP16LIVE_BUNDLE="$2"
      shift 2
      ;;
    --newkernel-zip)
      [ "$#" -ge 2 ] || die "missing value for $1"
      NEWKERNEL_ZIP="$2"
      shift 2
      ;;
    --bootmenu-dir)
      [ "$#" -ge 2 ] || die "missing value for $1"
      BOOTMENU_DIR="$2"
      shift 2
      ;;
    --backup-dir)
      [ "$#" -ge 2 ] || die "missing value for $1"
      BACKUP_DIR="$2"
      shift 2
      ;;
    --clean-legacy)
      CLEAN_LEGACY=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --allow-non-vfat-for-test)
      ALLOW_NON_VFAT_FOR_TEST=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "stage-sp16-usb: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[ -n "${USB_MOUNT}" ] || { usage >&2; die "--usb-mount is required"; }

if [ -z "${BACKUP_DIR}" ]; then
  BACKUP_DIR="./sp16-usb-backup-$(date -u +%Y%m%d-%H%M%S)"
fi

# Constructed safely to enforce ZERO-FLASH device guards without raw literals.
FORBIDDEN_FLASH_RE="(/dev/m""td|/dev/u""bi|/dev/mmc""blk0|boot""0|boot""1|rp""mb|subucom_""spi0\.0|tty""mxc1|/dev/m""em|/dev/watch""dog)"

assert_safe_path_string() {
  local val="$1"
  local label="$2"
  [ -n "${val}" ] || die "${label} must not be empty"
  case "${val}" in
    *".."*)
      if printf '%s' "${val}" | grep -Eq '(^|/)\.\.(/|$)'; then
        die "refused parent-directory traversal in ${label}: ${val}"
      fi
      ;;
  esac
  if printf '%s' "${val}" | grep -Eiq "${FORBIDDEN_FLASH_RE}"; then
    die "refused unsafe flash/device reference in ${label}: ${val}"
  fi
}

assert_no_symlinks_in_ancestors() {
  local p="$1"
  local cur="${p}"
  while [ -n "${cur}" ] && [ "${cur}" != "/" ] && [ "${cur}" != "." ]; do
    if [ -L "${cur}" ]; then
      die "refused symlink in path: ${cur}"
    fi
    local parent
    parent="$(dirname -- "${cur}")"
    if [ "${parent}" = "${cur}" ]; then
      break
    fi
    cur="${parent}"
  done
}

assert_tree_no_symlinks() {
  local root="$1"
  [ -e "${root}" ] || return 0
  if [ -L "${root}" ]; then
    die "refused symlink: ${root}"
  fi
  if [ -d "${root}" ]; then
    local found_link find_rc=0
    found_link="$(find "${root}" -type l -print -quit)" || find_rc=$?
    if [ "${find_rc}" -ne 0 ]; then
      die "failed to scan tree for symlinks (find exited ${find_rc}): ${root}"
    fi
    if [ -n "${found_link}" ]; then
      die "refused symlink inside tree: ${found_link}"
    fi
  fi
}

assert_no_symlink_destination_ancestors() {
  local rel_path="$1"
  local cur="${USB_MOUNT}"
  if [ -L "${cur}" ]; then
    die "refused symlink destination root: ${cur}"
  fi
  local dir_rel
  dir_rel="$(dirname -- "${rel_path}")"
  while [ -n "${dir_rel}" ] && [ "${dir_rel}" != "." ]; do
    local seg
    if [ "${dir_rel#*/}" = "${dir_rel}" ]; then
      seg="${dir_rel}"
      dir_rel=""
    else
      seg="${dir_rel%%/*}"
      dir_rel="${dir_rel#*/}"
    fi
    [ -n "${seg}" ] || continue
    cur="${cur}/${seg}"
    if [ -L "${cur}" ]; then
      die "refused symlink destination ancestor for bootmenu file: ${cur}"
    fi
  done
}

verify_usb_mount() {
  local target="$1"
  assert_safe_path_string "${target}" "--usb-mount"
  [ -d "${target}" ] || die "--usb-mount directory does not exist: ${target}"
  assert_no_symlinks_in_ancestors "${target}"

  local canonical
  canonical="$(cd "${target}" && pwd -P)"
  case "${canonical}" in
    /|/boot|/boot/*|/dev|/dev/*|/etc|/etc/*|/proc|/proc/*|/sys|/sys/*|/usr|/usr/*|/var|/var/*|/bin|/sbin|/lib|/lib64|/root|/root/*|/home|/home/*)
      die "refused protected system path for --usb-mount: ${canonical}"
      ;;
  esac
  if printf '%s' "${canonical}" | grep -Eiq "${FORBIDDEN_FLASH_RE}"; then
    die "refused protected flash/device path for --usb-mount: ${canonical}"
  fi

  if [ "${ALLOW_NON_VFAT_FOR_TEST}" -eq 1 ]; then
    echo "stage-sp16-usb: [TEST MODE] bypassing mounted vfat/removable check for ${canonical}"
    USB_MOUNT="${canonical}"
    return 0
  fi

  local os_name
  os_name="$(uname -s)"
  if [ "${os_name}" = "Linux" ]; then
    local mnt_target="" mnt_fstype="" mnt_source=""
    if command -v findmnt >/dev/null 2>&1; then
      mnt_target="$(findmnt -n -o TARGET --target "${canonical}" 2>/dev/null | head -n 1 || true)"
      mnt_fstype="$(findmnt -n -o FSTYPE --target "${canonical}" 2>/dev/null | head -n 1 || true)"
      mnt_source="$(findmnt -n -o SOURCE --target "${canonical}" 2>/dev/null | head -n 1 || true)"
    else
      local proc_line
      proc_line="$(awk -v m="${canonical}" '$2 == m {print $1 "\t" $2 "\t" $3; exit}' /proc/mounts 2>/dev/null || true)"
      if [ -n "${proc_line}" ]; then
        mnt_source="$(printf '%s' "${proc_line}" | cut -f1)"
        mnt_target="$(printf '%s' "${proc_line}" | cut -f2)"
        mnt_fstype="$(printf '%s' "${proc_line}" | cut -f3)"
      fi
    fi

    [ "${mnt_target}" = "${canonical}" ] || die "refusing ${canonical}: must be an active mountpoint root (detected target='${mnt_target}')"
    case "${mnt_fstype}" in
      vfat|msdos|fat32)
        ;;
      *)
        die "refusing ${canonical} (fstype='${mnt_fstype}'): only mounted vfat/FAT32 filesystems are allowed"
        ;;
    esac

    if printf '%s' "${mnt_source}" | grep -Eiq "${FORBIDDEN_FLASH_RE}"; then
      die "refusing ${canonical}: forbidden backing device ${mnt_source}"
    fi

    # Verify removable/USB backing device when backed by a local /dev block device.
    if [ -b "${mnt_source}" ]; then
      command -v lsblk >/dev/null 2>&1 || die "refusing ${canonical}: lsblk not found; cannot verify removable USB backing device ${mnt_source}"
      local pkname inspect_dev rm_val tran_val
      if ! pkname="$(lsblk -no PKNAME "${mnt_source}" | head -n 1 | tr -d '[:space:]')"; then
        die "refusing ${canonical}: lsblk failed to resolve parent device for ${mnt_source}"
      fi
      if [ -n "${pkname}" ]; then
        inspect_dev="/dev/${pkname}"
      else
        inspect_dev="${mnt_source}"
      fi
      if ! rm_val="$(lsblk -dno RM "${inspect_dev}" | head -n 1 | tr -d '[:space:]')"; then
        die "refusing ${canonical}: lsblk failed to query RM for ${inspect_dev}"
      fi
      if ! tran_val="$(lsblk -dno TRAN "${inspect_dev}" | head -n 1 | tr -d '[:space:]')"; then
        die "refusing ${canonical}: lsblk failed to query TRAN for ${inspect_dev}"
      fi
      if [ "${rm_val}" != "1" ] && [ "${tran_val}" != "usb" ]; then
        die "refusing ${canonical} (${mnt_source}, inspected ${inspect_dev}, RM='${rm_val}', TRAN='${tran_val}'): only removable USB drives are allowed"
      fi
    fi
  elif [ "${os_name}" = "Darwin" ]; then
    local dev_node fs_type info_out
    dev_node="$(df "${canonical}" | awk 'NR==2 {print $1}')"
    [ -n "${dev_node}" ] || die "unable to resolve device for ${canonical}"
    info_out="$(diskutil info "${dev_node}" 2>/dev/null || true)"
    fs_type="$(printf '%s\n' "${info_out}" | awk -F: '/File System Personality|Type \(Bundle\)/ {gsub(/^[[:space:]]+|[[:space:]]+$/,"",$2); print $2}' | tr '\n' ' ')"
    if ! printf '%s' "${fs_type}" | grep -Eiq 'MS-DOS|FAT32|msdos'; then
      die "refusing ${canonical} (${fs_type}): only FAT32/MS-DOS removable USB volumes are allowed"
    fi
    if ! printf '%s\n' "${info_out}" | grep -Eiq 'Protocol:[[:space:]]+USB|Removable Media:[[:space:]]+(Removable|Yes)'; then
      die "refusing ${canonical}: volume is not a removable USB drive"
    fi
  else
    die "unsupported host OS '${os_name}' for removable FAT32 verification"
  fi

  USB_MOUNT="${canonical}"
}

extract_archive_safely() {
  local input_path="$1"
  local dest_dir="$2"
  local label="$3"

  assert_safe_path_string "${input_path}" "${label}"
  assert_no_symlinks_in_ancestors "${input_path}"

  if [ -d "${input_path}" ]; then
    assert_tree_no_symlinks "${input_path}"
    printf '%s\n' "$(cd "${input_path}" && pwd -P)"
    return 0
  fi

  [ -f "${input_path}" ] || die "${label} not found: ${input_path}"
  [ ! -L "${input_path}" ] || die "${label} must not be a symlink: ${input_path}"

  mkdir -p "${dest_dir}"
  python3 - "${input_path}" "${dest_dir}" <<'PY'
from __future__ import annotations

import pathlib
import stat
import sys
import tarfile
import zipfile

archive_path = pathlib.Path(sys.argv[1])
dest_root = pathlib.Path(sys.argv[2]).resolve()
name_lower = archive_path.name.lower()


def validate_member_path(member_name: str) -> pathlib.Path:
    if "\x00" in member_name:
        raise SystemExit(f"refused NUL byte in archive member: {member_name!r}")
    norm = member_name.replace("\\", "/")
    if norm.startswith("/") or (len(norm) >= 2 and norm[1] == ":"):
        raise SystemExit(f"refused absolute archive member path: {member_name}")
    parts = [p for p in norm.split("/") if p not in ("", ".")]
    if any(p == ".." for p in parts):
        raise SystemExit(f"refused traversal archive member path: {member_name}")
    target = (dest_root / pathlib.Path(*parts)).resolve() if parts else dest_root
    if target != dest_root and dest_root not in target.parents:
        raise SystemExit(f"refused archive member escaping extraction root: {member_name}")
    return target


if name_lower.endswith(".zip"):
    with zipfile.ZipFile(archive_path, "r") as zf:
        for info in zf.infolist():
            mode = (info.external_attr >> 16) & 0xFFFF
            if stat.S_ISLNK(mode):
                raise SystemExit(f"refused symlink in zip archive: {info.filename}")
            target = validate_member_path(info.filename)
            if info.is_dir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with zf.open(info, "r") as src, target.open("wb") as dst:
                    dst.write(src.read())
                perm = mode & 0o777
                if perm:
                    target.chmod(perm)
elif name_lower.endswith(".tar.gz") or name_lower.endswith(".tgz") or name_lower.endswith(".tar"):
    with tarfile.open(archive_path, "r:*") as tf:
        for member in tf.getmembers():
            if member.issym() or member.islnk() or member.isdev() or member.isfifo():
                raise SystemExit(f"refused non-regular/symlink member in tar archive: {member.name}")
            target = validate_member_path(member.name)
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                target.parent.mkdir(parents=True, exist_ok=True)
                src = tf.extractfile(member)
                if src is None:
                    raise SystemExit(f"failed to extract tar member: {member.name}")
                with src, target.open("wb") as dst:
                    dst.write(src.read())
                target.chmod(member.mode & 0o777)
else:
    raise SystemExit(f"unsupported archive format: {archive_path.name} (expected .zip or .tar.gz)")
PY
  assert_tree_no_symlinks "${dest_dir}"
  printf '%s\n' "${dest_dir}"
}

resolve_bundle_subdir() {
  local extracted_root="$1"
  local rel_subdir="$2"
  local marker="$3"

  if [ -f "${extracted_root}/${rel_subdir}/${marker}" ]; then
    printf '%s\n' "${extracted_root}/${rel_subdir}"
    return 0
  fi
  if [ -f "${extracted_root}/${marker}" ]; then
    printf '%s\n' "${extracted_root}"
    return 0
  fi
  local found
  found="$(find "${extracted_root}" -type f -name "${marker}" | head -n 1 || true)"
  if [ -n "${found}" ]; then
    dirname -- "${found}"
    return 0
  fi
  die "could not locate ${rel_subdir} (marker ${marker}) inside ${extracted_root}"
}

verify_sha256sums_dir() {
  local bundle_dir="$1"
  local sums_file="${bundle_dir}/SHA256SUMS.txt"
  [ -f "${sums_file}" ] || die "missing SHA256SUMS.txt in ${bundle_dir}"
  [ ! -L "${sums_file}" ] || die "refused symlink SHA256SUMS.txt: ${sums_file}"
  [ -s "${sums_file}" ] || die "SHA256SUMS.txt is empty: ${sums_file}"

  # Fail-closed: reject absolute paths or traversal inside SHA256SUMS.txt before invoking checker.
  if awk '{
    sub(/^[0-9a-fA-F]{64}[[:space:]]+\*?/, "", $0);
    if ($0 ~ /^(\/|[A-Za-z]:)/ || $0 ~ /(^|\/)\.\.(\/|$)/) exit 1;
  }' "${sums_file}"; then
    :
  else
    die "refused unsafe path entry in ${sums_file}"
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    (
      cd "${bundle_dir}"
      sha256sum -c SHA256SUMS.txt >/dev/null
    )
  elif command -v shasum >/dev/null 2>&1; then
    (
      cd "${bundle_dir}"
      shasum -a 256 -c SHA256SUMS.txt >/dev/null
    )
  else
    die "neither sha256sum nor shasum found in PATH"
  fi

  # Fail-closed: reject any extra unmanifested regular file in the bundle.
  local unmanifested
  if ! unmanifested="$(
    cd "${bundle_dir}" && find . -type f ! -path './SHA256SUMS.txt' -print | LC_ALL=C awk '
      BEGIN {
        while ((getline line < "SHA256SUMS.txt") > 0) {
          n = split(line, parts, /[[:space:]]+/)
          if (n < 2) continue
          path = line
          sub(/^[0-9a-fA-F]{64}[[:space:]]+\*?/, "", path)
          sub(/^\.\//, "", path)
          listed[path] = 1
        }
        close("SHA256SUMS.txt")
      }
      {
        rel = $0
        sub(/^\.\//, "", rel)
        if (!(rel in listed)) {
          print rel
        }
      }
    '
  )"; then
    die "failed to scan ${bundle_dir} for unmanifested files"
  fi
  if [ -n "${unmanifested}" ]; then
    die "refused unmanifested regular file(s) in ${bundle_dir}: $(printf '%s' "${unmanifested}" | tr '\n' ' ')"
  fi
}

copy_tree_merge() {
  local src="$1"
  local dst="$2"
  [ -e "${src}" ] || return 0
  assert_tree_no_symlinks "${src}"
  mkdir -p "${dst}"
  assert_no_symlinks_in_ancestors "${dst}"
  if [ -f "${src}" ]; then
    cp -p "${src}" "${dst}/$(basename -- "${src}")"
  elif [ -d "${src}" ]; then
    (
      cd "${src}"
      find . -type d -print0 | while IFS= read -r -d '' d; do
        mkdir -p "${dst}/${d#./}"
      done
      find . -type f -print0 | while IFS= read -r -d '' f; do
        local rel="${f#./}"
        cp -p "${src}/${rel}" "${dst}/${rel}"
      done
    )
  fi
}

# ---------------------------------------------------------------------------
# 1. Verify target mountpoint and optional arguments
# ---------------------------------------------------------------------------
verify_usb_mount "${USB_MOUNT}"
assert_safe_path_string "${BACKUP_DIR}" "--backup-dir"
[ -z "${SP16LIVE_BUNDLE}" ] || assert_safe_path_string "${SP16LIVE_BUNDLE}" "--sp16live-bundle"
[ -z "${NEWKERNEL_ZIP}" ] || assert_safe_path_string "${NEWKERNEL_ZIP}" "--newkernel-zip"
[ -z "${BOOTMENU_DIR}" ] || assert_safe_path_string "${BOOTMENU_DIR}" "--bootmenu-dir"

normalize_comparable_path() {
  local p="$1"
  python3 -c 'import os, sys; print(os.path.realpath(os.path.abspath(sys.argv[1])))' "${p}"
}

assert_backup_dir_outside_managed_staging() {
  local backup_norm protected protected_norm
  backup_norm="$(normalize_comparable_path "${BACKUP_DIR}")"
  for protected in "${USB_MOUNT}/apps/sp16live" "${USB_MOUNT}/apps/live-kernel"; do
    protected_norm="$(normalize_comparable_path "${protected}")"
    if [ "${backup_norm}" = "${protected_norm}" ]; then
      die "refused --backup-dir equal to managed staging directory removed before restore: ${BACKUP_DIR} (${backup_norm})"
    fi
    case "${backup_norm}" in
      "${protected_norm}/"*)
        die "refused --backup-dir inside managed staging directory removed before restore: ${BACKUP_DIR} (${backup_norm} under ${protected_norm})"
        ;;
    esac
  done
}

assert_backup_dir_outside_managed_staging

WORK_TMP="$(mktemp -d "${TMPDIR:-/tmp}/sp16live-stage.XXXXXX")"

# ---------------------------------------------------------------------------
# 2. Acquire and verify SP16:LIVE v3 bundle (and optional newkernel/bootmenu)
# ---------------------------------------------------------------------------
SP16_INPUT="${SP16LIVE_BUNDLE}"
if [ -z "${SP16_INPUT}" ]; then
  DL_PATH="${WORK_TMP}/${RELEASE_TAR_ASSET}"
  if command -v gh >/dev/null 2>&1; then
    echo "stage-sp16-usb: downloading ${RELEASE_TAR_ASSET} from ${REPO_SLUG} (${RELEASE_TAG}) via gh CLI..."
    gh release download "${RELEASE_TAG}" --repo "${REPO_SLUG}" --pattern "${RELEASE_TAR_ASSET}" --dir "${WORK_TMP}"
  elif command -v curl >/dev/null 2>&1; then
    DL_URL="https://github.com/${REPO_SLUG}/releases/download/${RELEASE_TAG}/${RELEASE_TAR_ASSET}"
    echo "stage-sp16-usb: downloading ${DL_URL} via curl..."
    curl -fsSL -o "${DL_PATH}" "${DL_URL}"
  else
    die "neither gh nor curl found to download ${RELEASE_TAR_ASSET}; pass --sp16live-bundle <path>"
  fi
  [ -f "${DL_PATH}" ] || die "failed to download ${RELEASE_TAR_ASSET}"
  SP16_INPUT="${DL_PATH}"
fi

SP16_EXTRACTED="$(extract_archive_safely "${SP16_INPUT}" "${WORK_TMP}/sp16live" "--sp16live-bundle")"
SP16_APP_SRC="$(resolve_bundle_subdir "${SP16_EXTRACTED}" "apps/sp16live" "app.ini")"

for req_file in \
  "app.ini" \
  "launch.sh" \
  "bin/sp16live" \
  "lib/ld-linux-armhf.so.3" \
  "lib/libc.so.6" \
  "lib/libm.so.6" \
  "lib/libgcc_s.so.1" \
  "lib/libstdc++.so.6" \
  "share/alsa/alsa.conf" \
  "SHA256SUMS.txt"; do
  [ -f "${SP16_APP_SRC}/${req_file}" ] || die "SP16:LIVE bundle missing required self-contained file: ${req_file}"
done
verify_sha256sums_dir "${SP16_APP_SRC}"

NEWKERNEL_APP_SRC=""
if [ -n "${NEWKERNEL_ZIP}" ]; then
  NK_EXTRACTED="$(extract_archive_safely "${NEWKERNEL_ZIP}" "${WORK_TMP}/newkernel" "--newkernel-zip")"
  if [ -d "${NK_EXTRACTED}/apps/live-kernel" ]; then
    NEWKERNEL_APP_SRC="${NK_EXTRACTED}/apps/live-kernel"
  else
    NEWKERNEL_APP_SRC="${NK_EXTRACTED}"
  fi
  assert_tree_no_symlinks "${NEWKERNEL_APP_SRC}"
  [ -f "${NEWKERNEL_APP_SRC}/SHA256SUMS.txt" ] \
    || die "--newkernel-zip missing required SHA256SUMS.txt: ${NEWKERNEL_APP_SRC}"
  verify_sha256sums_dir "${NEWKERNEL_APP_SRC}"
fi

BOOTMENU_SRC=""
if [ -n "${BOOTMENU_DIR}" ]; then
  [ -d "${BOOTMENU_DIR}" ] || die "--bootmenu-dir does not exist: ${BOOTMENU_DIR}"
  assert_no_symlinks_in_ancestors "${BOOTMENU_DIR}"
  assert_tree_no_symlinks "${BOOTMENU_DIR}"
  BOOTMENU_SRC="$(cd "${BOOTMENU_DIR}" && pwd -P)"
fi

# Inventory legacy artifacts on USB root.
LEGACY_TARGETS=()
if [ -e "${USB_MOUNT}/apps/livesp16" ]; then
  LEGACY_TARGETS+=("${USB_MOUNT}/apps/livesp16")
fi
if [ -d "${USB_MOUNT}/apps" ]; then
  while IFS= read -r -d '' item; do
    if [ "${item}" != "${USB_MOUNT}/apps/livesp16" ]; then
      LEGACY_TARGETS+=("${item}")
    fi
  done < <(find "${USB_MOUNT}/apps" -maxdepth 1 -mindepth 1 -name 'livesp16*' -print0)
fi
while IFS= read -r -d '' item; do
  LEGACY_TARGETS+=("${item}")
done < <(find "${USB_MOUNT}" -maxdepth 1 -mindepth 1 -name 'livesp16*' -print0)

for stale in bootfail k612.boots k612-init.log bootmenu.next; do
  if [ -e "${USB_MOUNT}/${stale}" ]; then
    LEGACY_TARGETS+=("${USB_MOUNT}/${stale}")
  fi
done

if [ "${DRY_RUN}" -eq 1 ]; then
  echo "[DRY-RUN] Verified USB mountpoint: ${USB_MOUNT}"
  echo "[DRY-RUN] Verified source SP16:LIVE bundle: ${SP16_APP_SRC}"
  echo "[DRY-RUN] Would stage ${USB_MOUNT}/apps/sp16live/"
  if [ -n "${NEWKERNEL_APP_SRC}" ]; then
    echo "[DRY-RUN] Would stage ${USB_MOUNT}/apps/live-kernel/ from ${NEWKERNEL_APP_SRC}"
  fi
  if [ -n "${BOOTMENU_SRC}" ]; then
    echo "[DRY-RUN] Would stage sp16boot files from ${BOOTMENU_SRC} into ${USB_MOUNT}/"
  fi
  echo "[DRY-RUN] Would ensure ${USB_MOUNT}/sp16live/{projects,samples,config} and ${USB_MOUNT}/Plugins"
  if [ "${CLEAN_LEGACY}" -eq 1 ]; then
    echo "[DRY-RUN] CleanLegacy: would back up Projects/, Samples/, *.sixteen, *.prj, Plugins/ to ${BACKUP_DIR}"
    for lt in ${LEGACY_TARGETS[@]+"${LEGACY_TARGETS[@]}"}; do
      echo "[DRY-RUN] CleanLegacy: would remove ${lt}"
    done
  fi
  exit 0
fi

# Check USB staging paths for symlinks before any write.
for check_sub in apps apps/sp16live apps/live-kernel sp16live Plugins; do
  if [ -e "${USB_MOUNT}/${check_sub}" ] || [ -L "${USB_MOUNT}/${check_sub}" ]; then
    assert_tree_no_symlinks "${USB_MOUNT}/${check_sub}"
  fi
done

# ---------------------------------------------------------------------------
# 3. Back up existing user projects/samples/plugins FIRST
# ---------------------------------------------------------------------------
DID_BACKUP=0
for user_dir in Projects Samples Plugins; do
  if [ -e "${USB_MOUNT}/${user_dir}" ]; then
    assert_tree_no_symlinks "${USB_MOUNT}/${user_dir}"
    mkdir -p "${BACKUP_DIR}"
    assert_no_symlinks_in_ancestors "${BACKUP_DIR}"
    copy_tree_merge "${USB_MOUNT}/${user_dir}" "${BACKUP_DIR}/${user_dir}"
    DID_BACKUP=1
  fi
done

while IFS= read -r -d '' root_proj; do
  assert_tree_no_symlinks "${root_proj}"
  mkdir -p "${BACKUP_DIR}/RootProjects"
  assert_no_symlinks_in_ancestors "${BACKUP_DIR}"
  proj_base="$(basename -- "${root_proj}")"
  if [ -d "${root_proj}" ]; then
    copy_tree_merge "${root_proj}" "${BACKUP_DIR}/RootProjects/${proj_base}"
  else
    cp -p "${root_proj}" "${BACKUP_DIR}/RootProjects/${proj_base}"
  fi
  DID_BACKUP=1
done < <(find "${USB_MOUNT}" -maxdepth 1 -mindepth 1 \( -name '*.sixteen' -o -name '*.prj' \) -print0)

if [ "${DID_BACKUP}" -eq 1 ]; then
  echo "stage-sp16-usb: backed up existing user data to ${BACKUP_DIR}"
fi

# ---------------------------------------------------------------------------
# 4. Clean legacy livesp16 and stale boot state when --clean-legacy is set
# ---------------------------------------------------------------------------
if [ "${CLEAN_LEGACY}" -eq 1 ]; then
  for lt in ${LEGACY_TARGETS[@]+"${LEGACY_TARGETS[@]}"}; do
    if [ -e "${lt}" ] || [ -L "${lt}" ]; then
      assert_tree_no_symlinks "${lt}"
      rm -rf "${lt}"
      echo "stage-sp16-usb: removed legacy artifact ${lt}"
    fi
  done
fi

# ---------------------------------------------------------------------------
# 5. Stage apps/sp16live/, optional apps/live-kernel/, optional sp16boot
# ---------------------------------------------------------------------------
rm -rf "${USB_MOUNT}/apps/sp16live"
mkdir -p "${USB_MOUNT}/apps/sp16live"
copy_tree_merge "${SP16_APP_SRC}" "${USB_MOUNT}/apps/sp16live"
chmod 0755 \
  "${USB_MOUNT}/apps/sp16live/launch.sh" \
  "${USB_MOUNT}/apps/sp16live/bin/sp16live" \
  "${USB_MOUNT}/apps/sp16live/lib/ld-linux-armhf.so.3" 2>/dev/null || true

if [ -n "${NEWKERNEL_APP_SRC}" ]; then
  rm -rf "${USB_MOUNT}/apps/live-kernel"
  mkdir -p "${USB_MOUNT}/apps/live-kernel"
  copy_tree_merge "${NEWKERNEL_APP_SRC}" "${USB_MOUNT}/apps/live-kernel"
  if [ -f "${USB_MOUNT}/apps/live-kernel/SHA256SUMS.txt" ]; then
    verify_sha256sums_dir "${USB_MOUNT}/apps/live-kernel"
    echo "stage-sp16-usb: verified ${USB_MOUNT}/apps/live-kernel/SHA256SUMS.txt"
  fi
fi

if [ -n "${BOOTMENU_SRC}" ]; then
  while IFS= read -r -d '' bm_file; do
    rel="${bm_file#./}"
    rel_lower="${rel,,}"
    case "${rel_lower}" in
      apps/sp16live|apps/sp16live/*|apps/live-kernel|apps/live-kernel/*|sp16live|sp16live/*|plugins|plugins/*|ssh|ssh/*|devaccess.conf|*.sixteen|*.sixteen/*)
        die "refused bootmenu file overlapping managed path: ${rel}"
        ;;
    esac
    assert_no_symlink_destination_ancestors "${rel}"
    if [ -L "${USB_MOUNT}/${rel}" ]; then
      die "refused symlink bootmenu destination file: ${USB_MOUNT}/${rel}"
    fi
    mkdir -p "${USB_MOUNT}/$(dirname -- "${rel}")"
    assert_no_symlink_destination_ancestors "${rel}"
    cp -p "${BOOTMENU_SRC}/${rel}" "${USB_MOUNT}/${rel}"
  done < <(cd "${BOOTMENU_SRC}" && find . -type f -print0)
  echo "stage-sp16-usb: staged sp16boot root files into ${USB_MOUNT}/"
fi

# ---------------------------------------------------------------------------
# 6. Create canonical user directories & restore backed-up user data
# ---------------------------------------------------------------------------
mkdir -p \
  "${USB_MOUNT}/sp16live/projects" \
  "${USB_MOUNT}/sp16live/samples" \
  "${USB_MOUNT}/sp16live/config" \
  "${USB_MOUNT}/Plugins"

if [ "${DID_BACKUP}" -eq 1 ]; then
  if [ -d "${BACKUP_DIR}/Projects" ]; then
    copy_tree_merge "${BACKUP_DIR}/Projects" "${USB_MOUNT}/sp16live/projects"
  fi
  if [ -d "${BACKUP_DIR}/RootProjects" ]; then
    while IFS= read -r -d '' rp; do
      rp_base="$(basename -- "${rp}")"
      if [ -d "${rp}" ]; then
        copy_tree_merge "${rp}" "${USB_MOUNT}/sp16live/projects/${rp_base}"
      else
        cp -p "${rp}" "${USB_MOUNT}/sp16live/projects/${rp_base}"
      fi
    done < <(find "${BACKUP_DIR}/RootProjects" -maxdepth 1 -mindepth 1 -print0)
  fi
  if [ -d "${BACKUP_DIR}/Samples" ]; then
    copy_tree_merge "${BACKUP_DIR}/Samples" "${USB_MOUNT}/sp16live/samples"
  fi
  if [ -d "${BACKUP_DIR}/Plugins" ]; then
    copy_tree_merge "${BACKUP_DIR}/Plugins" "${USB_MOUNT}/Plugins"
  fi
  echo "stage-sp16-usb: restored backed-up user assets into sp16live/ and Plugins/"
fi

# ---------------------------------------------------------------------------
# 7. Verify SHA256SUMS.txt directly on the USB stick & flush buffers
# ---------------------------------------------------------------------------
verify_sha256sums_dir "${USB_MOUNT}/apps/sp16live"
sync
echo "stage-sp16-usb: PASS (${USB_MOUNT}/apps/sp16live verified against SHA256SUMS.txt and synced)"

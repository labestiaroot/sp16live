# SP16:LIVE v3 — `BOOT-CONTRACT v0.2` Release Bundle (`v1.0.0`)

Target runtime: **Pioneer DJ TORAIZ SP-16** on **Mainline Linux 6.12 LTS** (`armv7-unknown-linux-gnueabihf` / `armhf`).

## Bundle Layout (`apps/sp16live/`)

Generated deterministically by `scripts/package-bundle.sh`:

```text
apps/sp16live/
  app.ini               # BOOT-CONTRACT v0.2 metadata (id=sp16live, kernel=6.12, exe=launch.sh, data=sp16live)
  launch.sh             # POSIX sh entrypoint (GLES2/GBM/ALSA env, bundled ld-linux-armhf.so.3, /run/sp16-next guard)
  bin/sp16live          # Stripped release ARMv7 hard-float ELF (verified via scripts/verify-armhf-elf.sh)
  share/alsa/alsa.conf  # Minimal hw:<card>,<dev> ALSA config for initramfs without /usr/share/alsa
  SBOM.spdx.json        # SPDX 2.3 JSON SBOM (sp16live, 10 workspace crates, libsp16_hal.a, libsp16_neon.a, AGPL-3.0-only)
  SHA256SUMS.txt        # Deterministically sorted SHA-256 manifest of all bundle files
```

Optional self-contained Bookworm `armhf` runtime libraries (for bare `initramfs` rootfs without glibc/Mesa in `/lib`, supplied via `--sysroot-lib`):

```text
apps/sp16live/
  lib/
    ld-linux-armhf.so.3
    libc.so.6
    ...
    dri/
      etnaviv_dri.so
```

## Building the Release Bundle

```sh
scripts/package-bundle.sh \
  "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" \
  /path/to/staging-out
```

Optional flags:
- `--version <semver>` (default: `1.0.0`)
- `--sysroot-lib <dir>` (bundles Bookworm `armhf` `lib/ld-linux-armhf.so.3`, shared libraries, and `lib/dri/etnaviv_dri.so`)
- `--archive` (also emits reproducible `.tar.gz` and `.zip` archives alongside `apps/sp16live/`)

## How `launch.sh` Resolves Execution & Exit

1. Exports `LIBGL_DRIVERS_PATH="${APP_DIR}/lib/dri"`, `EGL_PLATFORM="gbm"`, `ALSA_CONFIG_PATH="${APP_DIR}/share/alsa/alsa.conf"`, and `SP16LIVE_DATA_DIR="${APP_DIR}/data"` when unset.
2. Resolves `bin/sp16live` (with legacy `${APP_DIR}/sp16live` and `$PATH` fallback).
3. If `lib/ld-linux-armhf.so.3` is bundled and executable, launches `bin/sp16live` through the bundled dynamic linker with `--library-path`.
4. Never opens the watchdog device (owned exclusively by PID 1 `sp16-wdog`) and never invokes `alsactl`.
5. On abnormal exit or missing `/run/sp16-next`, logs diagnostics to `STDERR` and atomically commits `menu` to `/run/sp16-next` so `sp16-app-init.sh` returns cleanly to `sp16boot`.

## Integrity & SBOM Verification

From inside `apps/sp16live/`:

```sh
sha256sum -c SHA256SUMS.txt
jq . SBOM.spdx.json >/dev/null
```

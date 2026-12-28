# SP16:LIVE v3 — `BOOT-CONTRACT v0.2` Release Bundle (`v2.0.0`)

Target runtime: **Pioneer DJ TORAIZ SP-16** on **Mainline Linux 6.12 LTS** (`armv7-unknown-linux-gnueabihf` / `armhf`).

## Legal & Trademark Notice

SP16:LIVE is an independent, open-source community project with **zero affiliation, endorsement, or sponsorship** from **Pioneer DJ**, **AlphaTheta Corporation**, or any of their affiliates. *Pioneer DJ*, *TORAIZ*, *TORAIZ SP-16*, and *PRO DJ LINK* are trademarks or registered trademarks of **AlphaTheta Corporation**. All execution runs strictly in volatile RAM (**Zero-Flash**); factory firmware is never modified.

## Bundle Layout (`apps/sp16live/`)

Generated deterministically by `scripts/package-bundle.sh`:

```text
apps/sp16live/
  app.ini               # BOOT-CONTRACT v0.2 metadata (id=sp16live, version=2.0.0, kernel=6.12, exe=launch.sh, data=sp16live)
  launch.sh             # POSIX sh entrypoint (GLES2/GBM/ALSA env, `exec` via bundled ld-linux-armhf.so.3)
  bin/sp16live          # Stripped release ARMv7 hard-float ELF (verified via scripts/verify-armhf-elf.sh)
  share/alsa/alsa.conf  # Minimal hw:<card>,<dev> ALSA config for initramfs without /usr/share/alsa
  SBOM.spdx.json        # SPDX 2.3 JSON SBOM (sp16live, 10 workspace crates, libsp16_hal.a, libsp16_neon.a, AGPL-3.0-only)
  SHA256SUMS.txt        # Deterministically sorted SHA-256 manifest of all bundle files
```

Self-contained `armhf` runtime libraries (for bare `initramfs` rootfs without glibc/libstdc++ in `/lib`, supplied via `--auto-sysroot` or `--sysroot-lib`):

```text
apps/sp16live/
  lib/
    ld-linux-armhf.so.3
    libc.so.6
    libm.so.6
    libgcc_s.so.1
    libstdc++.so.6
    dri/
      etnaviv_dri.so        # Optional Mesa etnaviv DRI driver (--require-dri fails closed if absent)
```

## Building the Release Bundle

```sh
scripts/package-bundle.sh \
  "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" \
  /path/to/staging-out \
  --auto-sysroot \
  --verify-qemu
```

Optional flags:
- `--version <semver>` (default: `2.0.0`, stamped directly into staged `app.ini` and `SBOM.spdx.json`)
- `--auto-sysroot` / `--sysroot-lib <dir>` (bundles `armhf` `lib/ld-linux-armhf.so.3`, `libc.so.6`, `libm.so.6`, `libgcc_s.so.1`, `libstdc++.so.6`, and `lib/dri/etnaviv_dri.so` when found in the sysroot)
- `--require-dri` (fail closed if `lib/dri/etnaviv_dri.so` is absent from the sysroot; otherwise warns cleanly)
- `--archive` (also emits reproducible `.tar.gz` and `.zip` archives alongside `apps/sp16live/`)

## How `launch.sh` Resolves Execution & Exit

1. Exports `LIBGL_DRIVERS_PATH="${APP_DIR}/lib/dri"`, `EGL_PLATFORM="gbm"`, `ALSA_CONFIG_PATH="${APP_DIR}/share/alsa/alsa.conf"`, and `SP16LIVE_DATA_DIR` (defaulting to `"${HOME}"` when `BOOTMENU_KERNEL=6.12` or `BOOTMENU_STICK` is set, otherwise `"${APP_DIR}/data"`) when unset.
2. Resolves `bin/sp16live` (with legacy `${APP_DIR}/sp16live` and `$PATH` fallback); if missing, writes `menu` to `/run/sp16-next` and exits `127`.
3. If `lib/ld-linux-armhf.so.3` is bundled and executable, `exec`s `bin/sp16live` directly through the bundled dynamic linker with `--library-path` so PID 1 `sp16-app-init.sh` `APP_PID` and `SIGTERM` target `sp16live` directly.
4. Never opens the watchdog device (owned exclusively by PID 1 `sp16-wdog`) and never invokes `alsactl`.
5. `sp16live` writes `/run/sp16-next` (`menu` or `poweroff`) on clean exit, and `sp16-app-init.sh` defaults cleanly to `menu` if `/run/sp16-next` is absent.

## Integrity & SBOM Verification

From inside `apps/sp16live/`:

```sh
sha256sum -c SHA256SUMS.txt
jq . SBOM.spdx.json >/dev/null
```

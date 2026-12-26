# SP16:LIVE v3 — `BOOT-CONTRACT v0.2` Bundle & USB/eMMC Deployment

Target runtime: **Pioneer DJ TORAIZ SP-16** on **Mainline Linux 6.12 LTS** (`armv7-unknown-linux-gnueabihf` / `armhf`).

## Archive Layout (`apps/sp16live/`)

Extracting `sp16live-nightly-v3-612-armhf.zip` or `.tar.gz` to the root of a FAT32 USB stick or eMMC `/apps` partition produces:

```text
apps/sp16live/
  app.ini               # BOOT-CONTRACT v0.2 metadata (kernel=6.12, exe=launch.sh, data=sp16live)
  launch.sh             # POSIX sh entrypoint (bundled ld-linux-armhf.so.3 or system sp16live fallback)
  sp16live              # Release ARMv7 hard-float binary
  share/alsa/alsa.conf  # Minimal hw:<card>,<dev> ALSA config for initramfs without /usr/share/alsa
  SHA256SUMS.txt        # Deterministic SHA-256 manifest of bundle files
```

Optional self-contained runtime libraries (for bare `initramfs` rootfs without glibc in `/lib`):

```text
apps/sp16live/
  lib/
    ld-linux-armhf.so.3
    libc.so.6
    ...
```

## How `launch.sh` Resolves Execution

1. Sets `ALSA_CONFIG_PATH` to `share/alsa/alsa.conf` if not already set in the environment.
2. Sets `SP16LIVE_DATA_DIR` to `<app_dir>/data` if not already set.
3. If `lib/ld-linux-armhf.so.3` is present and executable alongside `sp16live`, executes `sp16live` via the bundled dynamic linker with `--library-path <app_dir>/lib`.
4. Otherwise executes `<app_dir>/sp16live` directly (using `/lib/ld-linux-armhf.so.3` on the target rootfs), or falls back to `sp16live` in `$PATH`.

## Integrity Verification

From inside `apps/sp16live/`:

```sh
sha256sum -c SHA256SUMS.txt
```

# Contributing to SP16:LIVE

Thank you for contributing to **SP16:LIVE** (`labestiaroot/sp16live`), the clean-slate Rust standalone groovebox operating system for the Pioneer DJ TORAIZ SP-16 on Mainline Linux `6.12 LTS`.

Because SP16:LIVE runs directly on real embedded audio hardware (NXP i.MX6Quad, `1 GiB` DDR3, `0` swap, Triple-SSI codecs, Prophet-6 analog filter loop), every contribution must preserve **hardware survival**, **real-time determinism**, and **clean-room licensing**.

---

## 1. Non-Negotiable Engineering Rules

1. **100% Clean-Slate Original Code (`AGPL-3.0-only`):**
   - Never copy, paste, or port C/C++ implementations from external repositories or stock firmware binaries. Derive all designs strictly from [`docs/00-inception/`](./docs/00-inception/) and [`docs/reference/`](./docs/reference/).
2. **Hardware Survival Invariants:**
   - **`ZERO-FLASH`:** Never touch `/dev/mtd*`, `/dev/mtdblock*`, `/dev/ubi*`, raw `/dev/mmcblk0`, `boot0`/`boot1`/`rpmb`, `/dev/subucom_spi0.0`, `/dev/ttymxc1`, or `/dev/mem`.
   - **`H-05` & `ERR-11`:** Never read or write `GPIO3_IO29` (pin `93`); permanently hold `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) at `0`.
   - **`ERR-12`, `RED-09`, `INV-MS-BL`, `INV-MS-WDG`:** Use `mlockall(MCL_CURRENT)` only; close Triple-SSI ALSA slave-first; never write `/sys/class/backlight/backlight*`; never open `/dev/watchdog` (`sp16-wdog` is sole owner).
3. **Rust Safety & Real-Time Determinism:**
   - Workspace lints deny `warnings`, `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, and `dbg_macro` in production code.
   - Keep `sp16-core`, `sp16-dsp`, `sp16-seq`, and `sp16-hal-sys` strictly `#![no_std]`.
   - Keep `sp16-core`, `sp16-seq`, `sp16-model`, `sp16-ui`, `sp16-app`, and `sp16-sim` strictly `#![forbid(unsafe_code)]`.
   - Core 3 real-time audio paths (`sp16-audio`, `sp16-dsp`) must perform **zero heap allocations** (verified by `--features rt-audit`), **zero mutex/condvar locks**, and scrub all `NaN`/`Inf`/subnormals.
4. **Clean-Room Hygiene (`INV-FW-03`) & Line Endings:**
   - Pure **LF** line endings everywhere.
   - Zero literal RFC 1918 private IP addresses (use `${SP16_IP}` or link-local `169.254.16.16`), zero workstation host paths, zero cryptographic keys or secrets, and zero references to deprecated legacy project names.

---

## 2. Local Development Setup

Install Rust `1.80+` (`rustfmt`, `clippy`, `armv7-unknown-linux-gnueabihf` target), `gcc-arm-linux-gnueabihf`, `libc6-dev-armhf-cross`, `libc6-armhf-cross`, `libgcc-s1-armhf-cross`, `binutils-arm-linux-gnueabihf`, and `qemu-user` (or run [`scripts/env-setup.sh`](./scripts/env-setup.sh)).

Always keep build outputs outside the repository on native Linux ext4 and disable core dumps:

```sh
ulimit -c 0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/builds/sp16live}"
```

---

## 3. Pre-PR Verification Checklist

Run every check below before opening a pull request — CI enforces the exact same gates:

```sh
ulimit -c 0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/builds/sp16live}"

# 1. Static hygiene, formatting, no_std & clippy (default + rt-audit)
bash scripts/check-hygiene.sh
cargo fmt --all -- --check
cargo check -p sp16-core -p sp16-dsp -p sp16-seq -p sp16-hal-sys --no-default-features
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features sp16-audio/rt-audit -- -D warnings

# 2. Full host test suite & RT zero-allocation audit
cargo test --workspace
cargo test -p sp16-audio --features rt-audit

# 3. ARMv7 armhf cross-compile, ELF ABI verification & QEMU parity
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc
export CC_armv7_unknown_linux_gnueabihf=arm-linux-gnueabihf-gcc
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUNNER="qemu-arm -L /usr/arm-linux-gnueabihf"
cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app
bash scripts/verify-armhf-elf.sh "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live"
qemu-arm -L /usr/arm-linux-gnueabihf "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" --self-check
cargo test --target armv7-unknown-linux-gnueabihf -p sp16-core -p sp16-dsp -p sp16-hal-sys -p sp16-seq

# 4. Headless Wire-to-Glass simulator smoke
cargo run -p sp16-sim --bin sp16-sim -- --headless-smoke --out-dir "${CARGO_TARGET_DIR}/sim-out"
```

---

## 4. Testing Philosophy & Pull Requests

- **No Weak or Mocked E2E Tests:** Verify real behavior end-to-end (real audio signal RMS/peak/zero-NaN checks, real CBOR WAL crash recovery, real compiled C `.clap` plugins, real binary `.prj`/`.sp16` round-trips, real `800×480` framebuffer rendering). Never write source-string grep assertions in tests.
- **Frozen Specs:** Do not modify files inside `docs/00-inception/` without an explicit architectural RFC.
- **Commit & Changelog Style:** Use [Conventional Commits](https://www.conventionalcommits.org/) (`feat(...)`, `fix(...)`, `docs(...)`, `ci(...)`, `test(...)`) and update [`CHANGELOG.md`](./CHANGELOG.md) under `## [Unreleased]` following Keep a Changelog `1.1.0`.
- **Licensing:** All contributions are licensed under `AGPL-3.0-only` ([`LICENSE`](./LICENSE)).

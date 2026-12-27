# Security Policy — SP16:LIVE

## Hardware Survival & Security Guarantees

SP16:LIVE runs strictly in volatile DDR3 RAM (**Zero-Flash**) on Mainline Linux `6.12 LTS` (`labestiaroot/newkernel`, `BOOT-CONTRACT v0.2`). The following hardware-survival and memory-safety invariants are treated as **P0 security boundaries**:

1. **`ZERO-FLASH`:** Never opens or writes internal NAND/eMMC flash (`/dev/mtd*`, `/dev/mtdblock*`, `/dev/ubi*`, raw `/dev/mmcblk0`, `boot0`, `boot1`, `rpmb`), `/dev/subucom_spi0.0`, `/dev/ttymxc1`, `/dev/mem`, or `/dev/watchdog`.
2. **Hardware Safety (`H-05`, `ERR-11`, `ERR-12`, `RED-09`, `INV-MS-BL`):** Never touches `GPIO3_IO29` (power cut), holds `GPIO5_IO05` (`SEL_xDSF_THRU`) permanently at `0`, uses `mlockall(MCL_CURRENT)` only, closes ALSA streams slave-first, and uses DT-verified `pwm-backlight*` steps only.
3. **CLAP 1.2 Plugin Sandbox:** All third-party `.clap` binaries undergo zero-`unsafe` ELF32 `armhf` preflight (`ET_DYN`, `EM_ARM`, `EF_ARM_ABI_FLOAT_HARD`, `<= 32 MiB`, `clap_entry`, forbidden allocator interposition check), out-of-process crash-isolated `sp16live --clap-probe`, and RT quarantine (`3` overruns / `10 ms` / `5` NaNs).
4. **USB & Network Safety:** Staging scripts reject symlinks, Zip-Slip paths, and non-removable/flash block devices. Pro DJ Link runs with `SyncGuard` (`±15 BPM`) and `STAGE_LOCK`.
5. **Memory & Clean-Room Hygiene:** `#![forbid(unsafe_code)]` across pure-Rust crates, zero `unwrap()`/`expect()`/`panic!()` in production code, zero telemetry/phone-home, and `cargo audit` + `cargo deny` enforced in CI and Nightly Hardening.

## Reporting a Vulnerability

Please report security vulnerabilities or hardware-safety regressions privately via **GitHub Security Advisories** (`Security` -> `Report a vulnerability` on `labestiaroot/sp16live`) rather than opening a public issue. Include:

- Affected crate/module and commit SHA or release version.
- Minimal reproduction steps (or failing unit/QEMU test).
- Potential hardware-survival, audio-RT, or filesystem impact.

We aim to acknowledge reports within 72 hours and ship a verified fix with regression tests as soon as possible.

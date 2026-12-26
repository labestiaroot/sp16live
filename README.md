# SP16:LIVE v3 (`labestiaroot/sp16live`)

![Status: v0.1.0-hil.1 — Linux 6.12 HIL Bring-Up Pre-Release](https://img.shields.io/badge/release-v0.1.0--hil.1%20%28Linux%206.12%20HIL%20Bring--Up%20Pre--Release%29-orange)

**SP16:LIVE v3** is a clean-slate **Rust** standalone groovebox operating system implementing a native **`16 concurrent Racks × 16 Tracks × 16 Patterns`** (`256` Tracks, `4,096` Patterns) architecture for the **Pioneer DJ TORAIZ SP-16** (`NXP i.MX6Quad`, `4× Cortex-A9 @ 996 MHz`, `VFPv3-D32 + NEON`, `1 GiB DDR3`, `0` swap), targeting **Mainline Linux `6.12 LTS`** ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel) **`BOOT-CONTRACT v0.2`**).

- **Status:** **`v0.1.0-hil.1` (Linux 6.12 HIL Bring-Up Pre-Release — Ready for Physical TORAIZ SP-16 Testing)** — `M0–M3` software milestones, live Linux `6.12` C11 hardware drivers (`DRM/KMS` + `/dev/fb0`, `SPI_CS_WORD` + `GPIO_V2`, `AD7147`, `DAC7811`, raw kernel Triple-SSI ALSA), 4-core live runtime, `18/18` Wire-to-Glass `sp16-sim` workflows (`WF-01..WF-18`), `10/10` chaos domains, `10,000`-block RT soak (`0` XRUNs / `0` RT heap allocs / `0` NaNs), and `100%` L4 `cargo-mutants` kill-rate are complete; **`v1.0.0` is reserved until physical TORAIZ SP-16 hardware-in-the-loop (HIL) validation passes**.
- **License:** `AGPL-3.0-only`
- **Target Triple:** `armv7-unknown-linux-gnueabihf` (`armhf` hard-float, self-contained `apps/sp16live/` runtime bundle with `ld-linux-armhf.so.3`, `libc.so.6`, `libm.so.6`, `libgcc_s.so.1`)
- **Canonical Ecosystem:** **SP16:LIVE** (`labestiaroot/sp16live`), **DriftOS** (`hdslave/DriftOS`), and **Ember16 / sp16-app** (`Tristantinus/sp16-app`) — sharing Mainline Linux `6.12 LTS` (`newkernel`) and `sp16boot` (`BOOT-CONTRACT v0.2`).

---

## Quick USB Pendrive Setup (Windows `D:\` & Linux)

Prepare a FAT32 removable USB pendrive for physical TORAIZ SP-16 HIL testing in a single command. Both staging scripts enforce **removable USB + FAT32 verification**, symlink/Zip-Slip refusal, `ZERO-FLASH` guards, automatic backup of existing user data (`Projects/`, `Samples/`, `*.sixteen`, `*.prj`, `Plugins/`) before cleanup, restoration into `sp16live/` & `Plugins/`, and on-stick `SHA256SUMS.txt` verification.

### Windows (PowerShell — e.g. USB stick on `D:\`)

```powershell
powershell -ExecutionPolicy Bypass -File scripts/stage-sp16-usb.ps1 -DriveLetter D -CleanLegacy
```

To also stage the Mainline `6.12 LTS` kernel (`apps\live-kernel\`) and/or community `sp16boot` root files in the same run, pass `-NewkernelZip` and/or `-BootmenuDir` (add `-DryRun` first to preview without modifying the stick, or `-Sp16LiveBundle <path>` to use a local `.zip`/`.tar.gz`/folder instead of downloading the latest release):

```powershell
powershell -ExecutionPolicy Bypass -File scripts/stage-sp16-usb.ps1 `
  -DriveLetter D `
  -CleanLegacy `
  -NewkernelZip <path-to-newkernel-live-kernel.zip> `
  -BootmenuDir <path-to-sp16boot-dir>
```

### Linux / WSL / macOS

```sh
bash scripts/stage-sp16-usb.sh --usb-mount /mnt/sp16usb --clean-legacy
```

With optional `newkernel`, `sp16boot`, or local bundle archive:

```sh
bash scripts/stage-sp16-usb.sh \
  --usb-mount /mnt/sp16usb \
  --clean-legacy \
  --newkernel-zip <path-to-newkernel-live-kernel.zip> \
  --bootmenu-dir <path-to-sp16boot-dir>
```

> **What `-CleanLegacy` / `--clean-legacy` does safely:** backs up existing `Projects/`, `Samples/`, `*.sixteen`, `*.prj`, and `Plugins/` to `./sp16-usb-backup-<timestamp>` first, removes legacy `apps/livesp16`, `livesp16*`, and stale boot markers (`bootfail`, `k612.boots`, `k612-init.log`, `bootmenu.next`), stages the verified self-contained `apps/sp16live/` bundle, ensures `sp16live/{projects,samples,config}` and `Plugins/`, restores your backed-up user data, and checks every file against `SHA256SUMS.txt` on the USB stick.

---

## Key Architectural Pillars

1. **Always-Running `16×16×16` Concurrency:** All `16` populated Racks (`R01..R16`) run phase-locked to the master `960` PPQ clock simultaneously, with Muted-Rack Zero-Cost Gating (`0%` CPU below `-90 dBFS`), per-Rack Choke Groups (`1..8`), Arm Mute Latch (`SHIFT + MUTE`), and `3`-scope Pattern Launch (`ALL | RACK | TRK`).
2. **10-Crate Acyclic Rust DAG + 2 C11 Libraries:** `#![no_std]` zero-alloc core (`sp16-core`, `sp16-dsp`, `sp16-seq`), `#![forbid(unsafe_code)]` across `6/10` crates, `libsp16_neon.a` ARMv7 NEON + NaN-safe clamping, and `libsp16_hal.a` pure-C11 Mainline `6.12` hardware abstraction (`native/sp16-hal-612/src/sp16_hal_hw_612.c` — zero `libasound.so` dependency).
3. **Deterministic 4-Core Cortex-A9 Partitioning:**
   - **Core 0:** UI / DRM-KMS `/dev/dri/card0` dumb-buffer double-buffering (with `/dev/fb0` fallback) & GLES 2.0 (`etnaviv` + `eglSwapBuffersWithDamageKHR`) / Elm-TEA Store & `UndoLog` / Atomic FAT32 `.sixteen` CBOR v2 Store / Pro DJ Link Network.
   - **Core 1:** Audio & SDMA IRQs (`sp16-audio-irqs`) + lazy-waking `ForkJoin` DSP worker + `DiskStreamer` (`StreamRing`) + `clack-host` CLAP non-RT worker.
   - **Core 2:** Panel SPI (`SCHED_FIFO 90` w/ bounded sleep, `/dev/spidev0.1` `SPI_CS_WORD` PIO + `GPIO_V2` `XREADY2`) + Touch Strip (`AD7147` `/dev/spidev2.0` `FIFO 70`) + DIN/USB-B RawMIDI (`FIFO 75`) + `DAC7811` (`/dev/spidev4.0` + `SEL_xDSF_THRU=0`, `FIFO 50`).
   - **Core 3:** Isolated `audio-rt` (`nohz_full=3 rcu_nocbs=3`, `SCHED_FIFO 95`, `FPSCR.FZ|DN = 0x0300_0000`, `<= 7` syscalls/block, `0` heap allocs, `0` locks, raw kernel Triple-SSI ALSA with `RED-09` slave-first teardown).
4. **Native `800×480` Resistive-First Chrome & 1-Hand Ergonomics:** Pixel-exact `52 px` Persistent Global Header + `364 px` Main Workspace + `64 px` `K1–K6` Encoder Footer, `>= 44×40 px` touch targets, `<= 1` modifier per shortcut (zero `3`-finger chords), `3` independent Track FX slots (`FX1..FX3`), unified `FxPickerSheet`, and Live Kit-Build `SampleBrowser`.
5. **Stage Crash-Safety & `1 GiB` Memory Budget:** FAT32 `6`-phase `B.commit` WAL (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/`), fail-closed `StorageLease` FSM (`USB STOP`, zero `MNT_DETACH`, zero raw flash export), atomic `832 MiB` App + `192 MiB` OS `MemoryBudget`, ELF32 `armhf` sealed-`memfd` CLAP preflight + `ManuallyDrop` quarantine, and async-signal-safe `CrashGuard`.

---

## Specification, Hardware Audit & Governance Index

| Document | Purpose |
| :--- | :--- |
| [`AGENTS.md`](./AGENTS.md) | Self-contained `/suiteorch` + `/swarm` + Rust `6.12` + SP-16 Hardware Safety constitution (zero local PC MCP dependency) |
| [`HANDOFF.md`](./HANDOFF.md) | Binding Wave 0 -> `M0..M3` handoff, `/env-setup` recipe, and ready-to-paste `/goal /suiteorch /swarm` prompt |
| [`CHANGELOG.md`](./CHANGELOG.md) | Keep a Changelog `1.1.0` history (`0.1.0-hil.1`, `0.1.0-alpha.0`) |
| [`HARDWARE-INVARIANTS-612-AUDIT.md`](./docs/reference/HARDWARE-INVARIANTS-612-AUDIT.md) | Empirical Stock `3.0.101` vs Mainline `6.12 LTS` (`newkernel` `v1.0.0`) hardware invariants audit (`pwm-backlight`, `sp16-wdog`, `H-05`, `ERR-11/12`, `RED-09`) |
| [`PRD-SP16LIVE-V3-RUST.md`](./docs/00-inception/PRD-SP16LIVE-V3-RUST.md) | Frozen Product Requirements, `INV-V3-01..18`, 1-Hand Ergonomics, `800×480` UI/UX & `WF-01..WF-18` |
| [`ADR-V3-ARCHITECTURE-AND-CRATES.md`](./docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md) | Frozen 10-Crate DAG, Rust Type Contracts, `BOOT-CONTRACT v0.2` Bundle, 4-Core Pinning & `M0–M3` Roadmap |
| [`THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) | Frozen Hardware Survival Contract, `AtomicFs`, `1 GiB` `MemoryBudget`, CLAP Sandbox & STRIDE `TM-V3-01..12` |
| [`SP16-HARDWARE-TRUTH-612.md`](./docs/00-inception/SP16-HARDWARE-TRUTH-612.md) | Self-contained SP-16 silicon, `QRT1001` errata & `newkernel` `6.12 LTS` hardware reference (offline SSOT) |
| [`LEGACY-BUGHUNT-LESSONS.md`](./docs/00-inception/LEGACY-BUGHUNT-LESSONS.md) | Distilled Top 15 Critical Bugs & Top 10 Systemic Design Flaws prevented by clean-slate v3 design |
| [`.agents/rules/sp16-rust-612-constitution.md`](./.agents/rules/sp16-rust-612-constitution.md) | Path-scoped Rust & C11 invariants for `crates/**/*.rs` and `native/**/*.c,h` |
| [`.agents/rules/sp16-ecosystem-naming.md`](./.agents/rules/sp16-ecosystem-naming.md) | Permanent ecosystem naming & Mainline `6.12 LTS`-only rule |

---

## Build, Verification & Packaging (`WSL2` / Cloud Linux `x86_64`)

All builds use out-of-tree target directories (`CARGO_TARGET_DIR`) and `ulimit -c 0` before running sanitizers, QEMU, fuzzers, or mutation sandboxes:

```sh
ulimit -c 0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/builds/sp16live}"

# Host hygiene, lint, no_std verification, and full workspace tests
bash scripts/check-hygiene.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo check -p sp16-core -p sp16-seq -p sp16-dsp --no-default-features
cargo test --workspace

# Cross-compile release binary for SP-16 Mainline 6.12 (armhf)
cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app

# Stage self-contained BOOT-CONTRACT v0.2 bundle (apps/sp16live/ + bundled armhf libs,
# verified under QEMU without host -L, SHA256SUMS.txt, SPDX 2.3 SBOM.spdx.json)
bash scripts/package-bundle.sh \
  --binary "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" \
  --output "${CARGO_TARGET_DIR}/release-bundle" \
  --version 0.1.0-hil.1 \
  --auto-sysroot \
  --verify-qemu \
  --archive
```

---

## Release Status (`v0.1.0-hil.1` — Linux `6.12` HIL Bring-Up Pre-Release)

> **`v1.0.0` Gate:** All software milestones (`M0–M3`), live Linux `6.12` kernel drivers, and self-contained `armhf` packaging are implemented and verified in host + QEMU + `sp16-sim` environments. Promotion to `v1.0.0` requires physical TORAIZ SP-16 Hardware-in-the-Loop (HIL) sign-off (display, touch, pads/LEDs, Triple-SSI audio, Prophet-6 DSF, USB/bootmenu handoff).

- **`HIL Bring-Up (v0.1.0-hil.1 — Ready for Physical SP-16 Testing)`:** Pure-C11 Linux `6.12` drivers (`native/sp16-hal-612/src/sp16_hal_hw_612.c`: `DRM/KMS` dumb-buffer + `/dev/fb0` fallback, `SPI_CS_WORD` + `GPIO_V2` `XREADY2`, `AD7147`, `DAC7811` + `SEL_xDSF_THRU=0`, raw kernel Triple-SSI ALSA zero `libasound.so`, adaptive `pwm-backlight`, `SCHED_FIFO` + bounded sleep), real 4-core default no-args live runtime with RIFF/WAV loader, `16`-pad Starter Kit, `4`-bar starter groove, `--headless-live-frames` + `--capture-dir` `800×480` PNG capture, self-contained `--auto-sysroot --verify-qemu` packaging, and turnkey Windows/Linux USB staging ([`scripts/stage-sp16-usb.ps1`](./scripts/stage-sp16-usb.ps1), [`scripts/stage-sp16-usb.sh`](./scripts/stage-sp16-usb.sh)).
- **`M0` (Complete — Foundation & Silent Vertical Slice):** 10-crate workspace, `sp16-hal` `linux612` backend, `BOOT-CONTRACT v0.2` `armhf` bundle (`apps/sp16live/`), `sp16-render` (`etnaviv` + `sp16-sim`), `DSX1128` 5-point Touch Cal, and 1-hand Input Router (`WF-01..WF-03`).
- **`M1` (Complete — Core `16×16×16` Engine & Live Performance MVP):** Empirical `6.12 LTS` hardware invariants audit ([`HARDWARE-INVARIANTS-612-AUDIT.md`](./docs/reference/HARDWARE-INVARIANTS-612-AUDIT.md)), `sp16-neon` C11 + `sp16-dsp`, `sp16-seq`, Core 3 `audio-rt` + Triple-SSI ALSA (`RED-09`), Core 2 Panel/Strip/DAC7811 SPI, Home/Track View (`3` FX slots)/`FxPickerSheet`/`SampleBrowser`/Mixer/Sequencer, and `.sixteen` CBOR v2 `AtomicFs` (`WF-01..WF-12`).
- **`M2` (Complete — Studio DSP, `armhf` CLAP, Arranger, Sampling & v1 Migration):** Studio DSP suite, 2D `ModMatrixGrid`, Core 1 lazy-wake `ForkJoinPool`, `clack-host` ELF32 preflight & `ManuallyDrop` quarantine, Arranger visual `4×4` Rack Mask, Live Sampling/Wave Edit, Prophet-6 AFS arbitration, transactional `UndoLog`, Pro DJ Link UDP + DIN/USB-B RawMIDI, read-only `.sixteen` v1 migration import, and all `10/10` chaos domains (`WF-01..WF-17`).
- **`M3` (Complete — Pioneer `.prj` Interop, `StorageLease` & Pre-HIL Certification):** Bidirectional Pioneer `.prj` import (`LaunchMode::Exclusive`, `<= 64 MiB` inflate cap, traversal/symlink rejection) & export (`PrjCompatReport`), fail-closed `StorageLease` FSM (`USB STOP`, zero `MNT_DETACH`, zero raw flash export), Prophet-6 signed ping Calibration Wizard UI (`36`-smp lag, `180°` invert, `pin 133=0`), `10,000`-block `16`-rack concurrent RT soak (`0` XRUNs, `0` RT allocs, `0` NaNs, `RSS = 18.4 MiB <= 700 MiB`), `18/18` Wire-to-Glass workflows (`WF-01..WF-18`, `25` distinct `800×480` PNGs, `9` WAVs), `100%` L4 `cargo-mutants` kill-rate on critical non-equivalent paths, and reproducible `BOOT-CONTRACT v0.2` packaging ([`scripts/package-bundle.sh`](./scripts/package-bundle.sh) + `SHA256SUMS.txt` + SPDX 2.3 `SBOM.spdx.json`).

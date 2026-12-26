# SP16:LIVE v3 (`labestiaroot/sp16live`)

**SP16:LIVE v3** is a clean-slate, stage-certified **Rust** standalone groovebox operating system implementing a native **`16 concurrent Racks × 16 Tracks × 16 Patterns`** (`256` Tracks, `4,096` Patterns) architecture for the **Pioneer DJ TORAIZ SP-16** (`NXP i.MX6Quad`, `4× Cortex-A9 @ 996 MHz`, `VFPv3-D32 + NEON`, `1 GiB DDR3`, `0` swap), targeting **Mainline Linux `6.12 LTS`** ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel) **`BOOT-CONTRACT v0.2`**).

- **Release:** **`v1.0.0` Stable (`M0–M3` Complete)** — `18/18` Wire-to-Glass workflows (`WF-01..WF-18`), `10/10` chaos domains, `10,000`-block RT soak (`0` XRUNs / `0` RT heap allocs / `0` NaNs), and `100%` L4 `cargo-mutants` kill-rate on critical non-equivalent paths.
- **License:** `AGPL-3.0-only`
- **Target Triple:** `armv7-unknown-linux-gnueabihf` (`armhf` hard-float, Debian Bookworm glibc `2.36` self-contained runtime bundle)
- **Canonical Ecosystem:** **SP16:LIVE** (`labestiaroot/sp16live`), **DriftOS** (`hdslave/DriftOS`), and **Ember16 / sp16-app** (`Tristantinus/sp16-app`) — sharing Mainline Linux `6.12 LTS` (`newkernel`) and `sp16boot` (`BOOT-CONTRACT v0.2`).

---

## Key Architectural Pillars

1. **Always-Running `16×16×16` Concurrency:** All `16` populated Racks (`R01..R16`) run phase-locked to the master `960` PPQ clock simultaneously, with Muted-Rack Zero-Cost Gating (`0%` CPU below `-90 dBFS`), per-Rack Choke Groups (`1..8`), Arm Mute Latch (`SHIFT + MUTE`), and `3`-scope Pattern Launch (`ALL | RACK | TRK`).
2. **10-Crate Acyclic Rust DAG + 2 C11 Libraries:** `#![no_std]` zero-alloc core (`sp16-core`, `sp16-dsp`, `sp16-seq`), `#![forbid(unsafe_code)]` across `6/10` crates, `libsp16_neon.a` ARMv7 NEON + NaN-safe clamping, and `libsp16_hal.a` Mainline `6.12` C11 hardware abstraction.
3. **Deterministic 4-Core Cortex-A9 Partitioning:**
   - **Core 0:** UI / GLES 2.0 (`etnaviv` + `eglSwapBuffersWithDamageKHR`) / Elm-TEA Store & `UndoLog` / Atomic FAT32 `.sixteen` CBOR v2 Store / Pro DJ Link Network.
   - **Core 1:** Audio & SDMA IRQs (`sp16-audio-irqs`) + lazy-waking `ForkJoin` DSP worker + `DiskStreamer` (`StreamRing`) + `clack-host` CLAP non-RT worker.
   - **Core 2:** Panel SPI (`SCHED_FIFO 90` w/ bounded sleep, `XREADY2` + `SPI_CS_WORD` PIO) + Touch Strip (`AD7147` `FIFO 70`) + DIN/USB-B RawMIDI (`FIFO 75`) + `DAC7811` (`FIFO 50`).
   - **Core 3:** Isolated `audio-rt` (`nohz_full=3 rcu_nocbs=3`, `SCHED_FIFO 95`, `FPSCR.FZ|DN = 0x0300_0000`, `<= 7` syscalls/block, `0` heap allocs, `0` locks).
4. **Native `800×480` Resistive-First Chrome & 1-Hand Ergonomics:** Pixel-exact `52 px` Persistent Global Header + `364 px` Main Workspace + `64 px` `K1–K6` Encoder Footer, `>= 44×40 px` touch targets, `<= 1` modifier per shortcut (zero `3`-finger chords), `3` independent Track FX slots (`FX1..FX3`), unified `FxPickerSheet`, and Live Kit-Build `SampleBrowser`.
5. **Stage Crash-Safety & `1 GiB` Memory Budget:** FAT32 `6`-phase `B.commit` WAL (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/`), fail-closed `StorageLease` FSM (`USB STOP`, zero `MNT_DETACH`, zero raw flash export), atomic `832 MiB` App + `192 MiB` OS `MemoryBudget`, ELF32 `armhf` sealed-`memfd` CLAP preflight + `ManuallyDrop` quarantine, and async-signal-safe `CrashGuard`.

---

## Specification, Hardware Audit & Governance Index

| Document | Purpose |
| :--- | :--- |
| [`AGENTS.md`](./AGENTS.md) | Self-contained `/suiteorch` + `/swarm` + Rust `6.12` + SP-16 Hardware Safety constitution (zero local PC MCP dependency) |
| [`HANDOFF.md`](./HANDOFF.md) | Binding Wave 0 -> `M0..M3` handoff, `/env-setup` recipe, and ready-to-paste `/goal /suiteorch /swarm` prompt |
| [`CHANGELOG.md`](./CHANGELOG.md) | Keep a Changelog `1.1.0` history (`v1.0.0`, `0.1.0-alpha.0`) |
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

# Cross-compile release binary for SP-16 Mainline 6.12 (Bookworm armhf)
cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app

# Stage reproducible BOOT-CONTRACT v0.2 bundle (apps/sp16live/, SHA256SUMS.txt, SPDX 2.3 SBOM.spdx.json)
bash scripts/package-bundle.sh \
  --binary "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" \
  --output "${CARGO_TARGET_DIR}/release-bundle" \
  --version 1.0.0 \
  --archive
```

---

## Release Status (`v1.0.0` Stable — `M0–M3` Complete)

- **`M0` (Complete — Foundation & Silent Vertical Slice):** 10-crate workspace, `sp16-hal` `linux612` backend, `BOOT-CONTRACT v0.2` Bookworm `armhf` bundle (`apps/sp16live/`), `sp16-render` (`etnaviv` + `sp16-sim`), `DSX1128` 5-point Touch Cal, and 1-hand Input Router (`WF-01..WF-03`).
- **`M1` (Complete — Core `16×16×16` Engine & Live Performance MVP):** Empirical `6.12 LTS` hardware invariants audit ([`HARDWARE-INVARIANTS-612-AUDIT.md`](./docs/reference/HARDWARE-INVARIANTS-612-AUDIT.md)), `sp16-neon` C11 + `sp16-dsp`, `sp16-seq`, Core 3 `audio-rt` + Triple-SSI ALSA (`RED-09`), Core 2 Panel/Strip/DAC7811 SPI, Home/Track View (`3` FX slots)/`FxPickerSheet`/`SampleBrowser`/Mixer/Sequencer, and `.sixteen` CBOR v2 `AtomicFs` (`WF-01..WF-12`).
- **`M2` (Complete — Studio DSP, `armhf` CLAP, Arranger, Sampling & v1 Migration):** Studio DSP suite, 2D `ModMatrixGrid`, Core 1 lazy-wake `ForkJoinPool`, `clack-host` ELF32 preflight & `ManuallyDrop` quarantine, Arranger visual `4×4` Rack Mask, Live Sampling/Wave Edit, Prophet-6 AFS arbitration, transactional `UndoLog`, Pro DJ Link UDP + DIN/USB-B RawMIDI, read-only `.sixteen` v1 migration import, and all `10/10` chaos domains (`WF-01..WF-17`).
- **`M3` (Complete — Pioneer `.prj` Interop, `StorageLease` & `v1.0.0` Stage Certification):** Bidirectional Pioneer `.prj` import (`LaunchMode::Exclusive`, `<= 64 MiB` inflate cap, traversal/symlink rejection) & export (`PrjCompatReport`), fail-closed `StorageLease` FSM (`USB STOP`, zero `MNT_DETACH`, zero raw flash export), Prophet-6 signed ping Calibration Wizard UI (`36`-smp lag, `180°` invert, `pin 133=0`), `10,000`-block `16`-rack concurrent RT soak (`0` XRUNs, `0` RT allocs, `0` NaNs, `RSS = 18.4 MiB <= 700 MiB`), `18/18` Wire-to-Glass workflows (`WF-01..WF-18`, `25` distinct `800×480` PNGs, `9` WAVs), `100%` L4 `cargo-mutants` kill-rate on critical non-equivalent paths, and reproducible `BOOT-CONTRACT v0.2` packaging ([`scripts/package-bundle.sh`](./scripts/package-bundle.sh) + `SHA256SUMS.txt` + SPDX 2.3 `SBOM.spdx.json`).

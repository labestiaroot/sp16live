# SP16:LIVE v3 (`labestiaroot/sp16live`)

**SP16:LIVE v3** is a clean-slate, stage-certified **Rust** standalone groovebox operating system implementing a native **`16 concurrent Racks × 16 Tracks × 16 Patterns`** (`256` Tracks, `4,096` Patterns) architecture for the **Pioneer DJ TORAIZ SP-16** (`NXP i.MX6Quad`, `4× Cortex-A9 @ 996 MHz`, `VFPv3-D32 + NEON`, `1 GiB DDR3`, `0` swap), targeting **Mainline Linux `6.12 LTS`** ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel) **`BOOT-CONTRACT v0.2`**).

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
5. **Stage Crash-Safety & `1 GiB` Memory Budget:** FAT32 `6`-phase `B.commit` WAL (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/`), atomic `832 MiB` App + `192 MiB` OS `MemoryBudget`, ELF32 `armhf` sealed-`memfd` CLAP preflight + `ManuallyDrop` quarantine, and async-signal-safe `CrashGuard`.

---

## Wave 0 Specification & Governance Index

| Document | Purpose |
| :--- | :--- |
| [`AGENTS.md`](./AGENTS.md) | Self-contained `/suiteorch` + `/swarm` + Rust `6.12` + SP-16 Hardware Safety constitution (zero local PC MCP dependency) |
| [`HANDOFF.md`](./HANDOFF.md) | Binding Wave 0 -> `M0..M3` handoff, `/env-setup` recipe, and ready-to-paste `/goal /suiteorch /swarm` prompt |
| [`CHANGELOG.md`](./CHANGELOG.md) | Keep a Changelog `1.1.0` history (`0.1.0-alpha.0`) |
| [`PRD-SP16LIVE-V3-RUST.md`](./docs/00-inception/PRD-SP16LIVE-V3-RUST.md) | Frozen Product Requirements, `INV-V3-01..18`, 1-Hand Ergonomics, `800×480` UI/UX & `WF-01..WF-18` |
| [`ADR-V3-ARCHITECTURE-AND-CRATES.md`](./docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md) | Frozen 10-Crate DAG, Rust Type Contracts, `BOOT-CONTRACT v0.2` Bundle, 4-Core Pinning & `M0–M3` Roadmap |
| [`THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) | Frozen Hardware Survival Contract, `AtomicFs`, `1 GiB` `MemoryBudget`, CLAP Sandbox & STRIDE `TM-V3-01..12` |
| [`SP16-HARDWARE-TRUTH-612.md`](./docs/00-inception/SP16-HARDWARE-TRUTH-612.md) | Self-contained SP-16 silicon, `QRT1001` errata & `newkernel` `6.12 LTS` hardware reference (offline SSOT) |
| [`LEGACY-BUGHUNT-LESSONS.md`](./docs/00-inception/LEGACY-BUGHUNT-LESSONS.md) | Distilled Top 15 Critical Bugs & Top 10 Systemic Design Flaws prevented by clean-slate v3 design |
| [`.agents/rules/sp16-rust-612-constitution.md`](./.agents/rules/sp16-rust-612-constitution.md) | Path-scoped Rust & C11 invariants for `crates/**/*.rs` and `native/**/*.c,h` |
| [`.agents/rules/sp16-ecosystem-naming.md`](./.agents/rules/sp16-ecosystem-naming.md) | Permanent ecosystem naming & Mainline `6.12 LTS`-only rule |

---

## Build & Verification Environment (`WSL2` / Cloud Linux `x86_64`)

All builds use out-of-tree target directories (`CARGO_TARGET_DIR`) and `ulimit -c 0` before running sanitizers, QEMU, fuzzers, or mutation sandboxes:

```sh
ulimit -c 0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/builds/sp16live}"

# Host lint, no_std verification, and tests
cargo clippy --workspace --all-targets -- -D warnings
cargo check -p sp16-core -p sp16-seq -p sp16-dsp --no-default-features
cargo test --workspace

# Cross-compile release binary for SP-16 Mainline 6.12 (Bookworm armhf)
cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app
```

---

## Milestone Roadmap (`M0 -> M3`)

- **`M0` (Foundation & Silent Vertical Slice):** 10-crate workspace, `sp16-hal` `linux612` backend, `BOOT-CONTRACT v0.2` Bookworm `armhf` bundle (`apps/sp16live/`), `sp16-render` (`etnaviv` + `sp16-sim`), `DSX1128` 5-point Touch Cal, and 1-hand Input Router.
- **`M1` (Core `16×16×16` Engine & Live Performance MVP):** `sp16-neon` C11 + `sp16-dsp`, `sp16-seq`, Core 3 `audio-rt` + Triple-SSI ALSA (`RED-09`), Core 2 Panel/Strip/DAC7811 SPI, Home/Track View (`3` FX slots)/`FxPickerSheet`/`SampleBrowser`/Mixer/Sequencer, and `.sixteen` CBOR v2 `AtomicFs`.
- **`M2` (Studio DSP, `armhf` CLAP, Arranger, Sampling & v1 Migration):** Studio DSP suite, `clack-host` out-of-process probe & quarantine, Arranger visual `4×4` Rack Mask, Live Sampling/Wave Edit, Prophet-6 AFS arbitration, transactional `UndoLog`, Pro DJ Link UDP, and read-only `.sixteen` v1 migration import.
- **`M3` (Pioneer `.prj` Interop & Stage Certification):** Bidirectional `.prj` import/export, USB-B `S1R72V27` + DIN MIDI sync certification, 2-hour SP-16 thermal/xrun soak (`0 XRUNs`), and `100%` `WF-01..WF-18` + `L4` mutation pass.

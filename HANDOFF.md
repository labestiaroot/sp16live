# Binding Handoff — `labestiaroot/sp16live` (SP16:LIVE v3 Clean-Room Rust OS)

- **Originating Studio Session:** `conversation://ad3f986d-50a4-4154-8122-1f6068693c6e`
- **Frozen Blueprint Checkpoint:** `V3-W0-blueprint-freeze`
- **Target Repository:** `https://github.com/labestiaroot/sp16live` (`AGPL-3.0-only`, **PUBLIC** — 100% `INV-FW-03` clean-room)
- **Execution Mode:** Antigravity Remote Agent Cloud (`/goal` + `/suiteorch` + `/swarm`, using installed `/suiteorch` & `sp16-atlas` plugins when active, with `docs/00-inception/` + `docs/reference/` as full offline fallback)

---

## 1. Authoritative Pre-Flight Reading, Reference Map & External Repos

Before writing any code, Remote Agents MUST inspect the repo-bundled SSOT constitution, frozen Wave 0 specs, and offline Reference Atlas (remember: **100% clean-slate Rust** — never copy or port C/C++ code from external reference repos):

| Surface | Path | Purpose |
| :--- | :--- | :--- |
| **Agent Constitution & Skill** | [`AGENTS.md`](./AGENTS.md), [`.agents/rules/sp16-clean-slate-and-references.md`](./.agents/rules/sp16-clean-slate-and-references.md), [`.agents/rules/sp16-rust-612-constitution.md`](./.agents/rules/sp16-rust-612-constitution.md), [`.agents/rules/sp16-ecosystem-naming.md`](./.agents/rules/sp16-ecosystem-naming.md), [`.agents/skills/sp16-v3-autopilot/SKILL.md`](./.agents/skills/sp16-v3-autopilot/SKILL.md) | Non-negotiable `/suiteorch` SoD rules, clean-slate Rust mandate, `6.12` hardware traps, canonical naming, and autonomous wave gate skill. |
| **Wave 0 Frozen Blueprints** | [`docs/00-inception/SP16-HARDWARE-TRUTH-612.md`](./docs/00-inception/SP16-HARDWARE-TRUTH-612.md)<br>[`docs/00-inception/PRD-SP16LIVE-V3-RUST.md`](./docs/00-inception/PRD-SP16LIVE-V3-RUST.md)<br>[`docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md`](./docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md)<br>[`docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md)<br>[`docs/00-inception/LEGACY-BUGHUNT-LESSONS.md`](./docs/00-inception/LEGACY-BUGHUNT-LESSONS.md) | Reconciled hardware truth (`6.12`), PRD (`16×16×16`, `WF-01..WF-18`), 10-crate DAG + `libsp16_hal.a`/`libsp16_neon.a`, STRIDE + `CrashGuard` + `MemoryBudget`, and top 25 historical pitfalls. |
| **Bundled Reference Atlas (`docs/reference/`)** | [`docs/reference/FULL-FORENSIC-BUGHUNT-LEDGER.md`](./docs/reference/FULL-FORENSIC-BUGHUNT-LEDGER.md)<br>[`docs/reference/SCREEN-COMPARISON-STOCK-V2-V3.md`](./docs/reference/SCREEN-COMPARISON-STOCK-V2-V3.md)<br>[`docs/reference/DESIGN-TRADEOFFS-AND-UX-DECISIONS.md`](./docs/reference/DESIGN-TRADEOFFS-AND-UX-DECISIONS.md)<br>[`docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md`](./docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md)<br>[`docs/reference/hardware-atlas/`](./docs/reference/hardware-atlas/README.md)<br>[`docs/reference/hal-contract/`](./docs/reference/hal-contract/hal-contract.json)<br>[`docs/reference/screens-and-workflows/screen-and-workflow-catalog.md`](./docs/reference/screens-and-workflows/screen-and-workflow-catalog.md)<br>[`docs/reference/visual-gallery/README.md`](./docs/reference/visual-gallery/README.md)<br>[`docs/reference/linux-612-ecosystem.md`](./docs/reference/linux-612-ecosystem.md) | Complete offline `sp16-atlas` fallback: `66 P0`·`112 P1`·`~57 P2` forensic ledger; `91` stock -> `53/45` v2 -> `10` v3 screen matrix; `ADR-TWL-10` 1-hand UX & Rust/`6.12` tradeoffs; `WF-01..18` + `10`-domain chaos & L4 matrix; `15` hardware/QRT1001/Megasonda docs; `sp16-hal` JSONs; `45/53` screens + `42` popups + `196` params; **`196` clean-room `800×480` PNGs** (`11` contact sheets + `179` shots for `46/46` screens, `66/66` popups, `24/24` FX visuals + `5` media + `1` plugin); and `6.12` ecosystem specs. |
| **Read-Only External Repos (`labestiaroot/*` vs Offline)** | Accessible read-only: `labestiaroot/livesp16` (`two-layer`), `labestiaroot/newkernel` (`main`), `labestiaroot/sp16-atlas` (`main`)<br>Offline-distilled ONLY: `hdslave/DriftOS`, `Tristantinus/sp16-app` | `labestiaroot/*` repos provide read-only `6.12` kernel/`BOOT-CONTRACT v0.2`/anti-pattern study (zero code porting). `DriftOS` and `Ember16` (`sp16-app`) are **NOT accessible from `labestiaroot/*` cloud scopes — do NOT attempt to clone them**; use [`docs/reference/linux-612-ecosystem.md`](./docs/reference/linux-612-ecosystem.md). |

---

## 2. Cloud Sandbox Setup Command (`/env-setup`)

Execute once on Antigravity Remote Agent Cloud provisioning (Ubuntu `24.04` sandbox) and export out-of-tree target directory before running Cargo:

```bash
bash scripts/env-setup.sh
export CARGO_TARGET_DIR="$HOME/builds/sp16live"
export RUSTC_WRAPPER=sccache
```

Verification baseline (all must succeed cleanly after setup):

```bash
bash scripts/check-hygiene.sh
cargo check --workspace
```

---

## 3. Binding Architectural SSOT Decisions (Locked at `V3-W0-blueprint-freeze`)

- **Canonical Persistence:** `.sixteen` CBOR v2 bundle (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/`) committed via FAT32 `6`-phase `B.commit` WAL (`AtomicFs`). `rack-*.cbor` is banned; legacy CBOR v1 is read-only imported and migrated into a new v2 copy.
- **Canonical Launch Contract:** `BOOT-CONTRACT v0.2` (`labestiaroot/newkernel` + Tristan's `bootmenu`), `apps/sp16live/app.ini` (`kernel=6.12`, `exe=launch.sh`, `data=sp16live`), Bookworm `armhf` (`armv7-unknown-linux-gnueabihf`), clean exit via `/run/sp16-next` (`menu` | `poweroff`).
- **Canonical 4-Core Pinning:** **Core 0** UI/GLES2 `etnaviv`/Store/Net (`SCHED_OTHER`), **Core 1** Audio/SDMA IRQs (`sp16-audio-irqs`) + lazy `ForkJoin` (`FIFO 80`) + `DiskStreamer` (`FIFO 45`) + CLAP worker, **Core 2** Panel SPI (`FIFO 90` w/ bounded `3 ms` sleep + `XREADY2`) + Strip `AD7147` (`FIFO 70`) + MIDI (`FIFO 75`) + `DAC7811` (`FIFO 50`), **Core 3** (`nohz_full=3 rcu_nocbs=3`) `audio-rt` (`FIFO 95`, `FPSCR.FZ|DN = 0x0300_0000`, `<= 7` syscalls/block).
- **Canonical Memory & DSP Bounds:** `1,024 MiB` (`0` swap) = `192 MiB` OS + `832 MiB` App (`448` SamplePool + `128` CLAP + `64` Undo + `64` FX + `64` Import + `32` UI + `32` Core); `48` polyphonic voices, `64` active Track FX chains, `3` FX slots/Track, `3` FX slots/Rack, `3` Send A/B slots, `4` Master slots, `80%` warn / `85%` auto-shed (`0%` voice/FX CPU on muted Racks past `-90 dBFS`).
- **Clean-Room Public Hygiene (`INV-FW-03`):** Zero host paths, zero RFC 1918 IPs, zero `dm-crypt` keys/filenames, zero legacy deprecated names, pure LF line endings.

---

## 4. Milestone Roadmap (`M0 -> M1 -> M2 -> M3`)

1. **`M0` — Foundation, Hardware HAL & `800×480` Chrome (`WF-01..WF-03`):** `sp16-core`, `sp16-hal-sys` (`6.12`-only `spidev` + `GPIO_V2` + `libsp16_hal.a`), `BOOT-CONTRACT v0.2` bundle, `CrashGuard`, `sp16-render` + `52+364+64 px` persistent Chrome, `DSX1128` 5-point affine cal, 1-hand router.
2. **`M1` — Core `16×16×16` Engine & Live MVP (`WF-04..WF-12`):** `sp16-dsp` + `libsp16_neon.a` (`FZ|DN` + `NaN` scrub), `sp16-seq` (`3`-scope launch, polymeter, Arm Mute Latch), `sp16-audio` (`4`-core lock-free engine, Muted-Rack Zero-Cost Gate, `RED-09`), `sp16-model` (`.sixteen` CBOR v2 + `B.commit` WAL), Track View `FX1..FX3`, `FxPickerSheet`, live-kit `SampleBrowser`, 2-level Mixer, `sp16-sim` headless PNG/WAV verification.
3. **`M2` — Studio DSP, `armhf` CLAP, Arranger & Migration (`WF-13..WF-17`):** Studio EQ/Comp+Sidechain DAG/MultiDelay/MultiReverb/Saturator, `clack-host` out-of-process probe/quarantine + inline Instrument/FX hosting, Arranger visual `4×4` Rack Mask, Live Sampling/Wave Edit/Resample, Prophet-6 AFS exclusive arbitration (`ERR-11` pin `133=0`), `SHIFT + SelectorPush` Context Action Sheet, `>= 64`-step Undo (`SHIFT + BACK`), read-only `.sixteen` v1 migration.
4. **`M3` — Pioneer `.prj` Interop & Stage Certification (`WF-18`):** Bidirectional `.prj` import/export (`LaunchMode::Exclusive`), USB-B UAC2/MIDI & DIN MIDI clock cert, `USB STOP` safe unmount, 30-min hardware soak parity (`sp16-sim` + HIL target `0 XRUNs`, `RSS <= 700 MiB`), `100%` CI + QEMU ARMv7 + `100%` `cargo-mutants` killed on `sp16-core`/`sp16-seq`/`sp16-model`.

---

## 5. Copy-Paste `/goal` Launch Prompt (Antigravity Remote Agent Cloud)

```text
/goal /suiteorch run /swarm balanced Using sp16-v3-autopilot, AGENTS.md, docs/00-inception/*, and docs/reference/* as sole offline SSOT,
implement SP16:LIVE v3 sequentially M0 -> M1 -> M2 -> M3 with Zero-Touch L0 SoD (dev-* crates/+native/+packaging/; qa-* tests/; docs-* docs/+CHANGELOG.md).
Build out-of-tree (CARGO_TARGET_DIR="$HOME/builds/sp16live", ulimit -c 0), keep #![no_std] on core crates, pure LF, and zero INV-FW-03 leaks or flash/watchdog writes.
Gate every milestone 100% PASS on: bash scripts/check-hygiene.sh, clippy -D warnings, cargo llvm-cov --workspace, and armhf cross-build + verify-armhf-elf.sh + qemu-arm tests,
plus sp16-sim --headless-smoke (WAV + 800x480 PNG WF-01..WF-18 parity) and cargo-mutants (sp16-core, sp16-seq, sp16-model) before opening the PR.
```

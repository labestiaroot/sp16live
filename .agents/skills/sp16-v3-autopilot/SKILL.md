---
name: sp16-v3-autopilot
description: Repo-native Antigravity Cloud execution skill for labestiaroot/sp16live enforcing /suiteorch wave discipline, Zero-Touch L0->L1->L2 SoD, offline docs/reference hardware/HAL/screen truth, QEMU ARMv7 parity, sp16-sim Wire-to-Glass WAV/PNG certification, and L4 cargo-mutants gates without local PC plugins or MCP.
---

# `sp16-v3-autopilot` — Cloud Remote Agent Execution Playbook

Activate automatically on every `/goal`, `/suiteorch`, or `/swarm` execution wave inside `labestiaroot/sp16live`.

---

## 1. Mandatory Pre-Flight Reading & Clean-Slate Mandate (Plugins + Offline Fallback)

Use **`TheOrchestratorSuite` (`/suiteorch`)** and **`sp16-atlas` MCP** plugins actively whenever installed and active in your session; whenever an MCP server is unavailable, use the bundled `docs/00-inception/` and `docs/reference/` directories as complete offline fallback.

1. **Clean-Slate Rust & No-Porting Rule:** Build 100% original Rust crates from `docs/00-inception/*` SSOT contracts — **NEVER** copy or port C/C++ code, structs, or v2 UX bugs from `livesp16`, `DriftOS`, or `Ember16` (`sp16-app`).
2. **Constitution & Scope Rules:** `AGENTS.md`, `.agents/rules/sp16-clean-slate-and-references.md`, `.agents/rules/sp16-rust-612-constitution.md`, `.agents/rules/sp16-ecosystem-naming.md`.
3. **Frozen Architecture & Survival Contracts:**
   - `docs/00-inception/SP16-HARDWARE-TRUTH-612.md`
   - `docs/00-inception/PRD-SP16LIVE-V3-RUST.md`
   - `docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md`
   - `docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`
   - `docs/00-inception/LEGACY-BUGHUNT-LESSONS.md`
4. **Offline Clean-Room Reference, Screen, Gallery, Forensic & Chaos Atlas (`docs/reference/`):**
   - `docs/reference/FULL-FORENSIC-BUGHUNT-LEDGER.md` (`66 P0` · `112 P1` · `~57 P2`, `10` systemic flaws, `42+15` popups, `12`-subsystem HAL `6.12` delta)
   - `docs/reference/SCREEN-COMPARISON-STOCK-V2-V3.md` (`91` stock `LS_L_*` -> `53/45` v2 -> `10` v3 surfaces + `196/196` gallery links)
   - `docs/reference/DESIGN-TRADEOFFS-AND-UX-DECISIONS.md` (`ADR-TWL-10` controls, `FocusContext`, `FxPickerSheet`/`FX1..3`, Rust/`6.12`/NEON tradeoffs)
   - `docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md` (Anti-Weak-Testing Constitution, `1:1` traceability, `10`-domain chaos matrix, L4 `cargo-mutants` `100%`)
   - `docs/reference/hardware-atlas/` (protocols, `QRT1001` schematics, Megasonda live measurements, service modes)
   - `docs/reference/hal-contract/hal-contract.json` & `hal-symbols-catalog.json`
   - `docs/reference/screens-and-workflows/screen-and-workflow-catalog.md` (`45` unique/`53` screens, `42` popups, `196` params, `WF-01..WF-18`)
   - `docs/reference/visual-gallery/README.md` (`196` clean-room `800×480` PNGs: `11` contact sheets + `179` shots covering `46/46` screens, `66/66` popups, `24/24` FX visuals + `5` media + `1` plugin — layout reference only, zero v2 UX defect porting)
   - `docs/reference/linux-612-ecosystem.md` (`BOOT-CONTRACT v0.2`, `newkernel`, `DriftOS`, `Ember16` `panel-612`)

---

## 2. `/suiteorch` Hierarchical Wave Discipline (`M0 -> M1 -> M2 -> M3`)

1. **Zero-Touch L0 & L1 Leads:** `orchestrator` (`L0`) and Leads (`L1`: `lead-backend`, `lead-frontend`, `security-director`, `qa-chaos-director`) plan, dispatch `L2` specialists, verify diffs, and advance checkpoints without directly editing `crates/`, `native/`, `packaging/`, or `tests/`.
2. **Strict Separation of Duties (SoD):**
   - Production writers (`dev-*`) edit `crates/`, `native/`, `packaging/` ONLY — never `tests/`.
   - QA writers (`qa-test-engineer`, `qa-coverage-auditor`, `qa-mutation-auditor`) edit `tests/` ONLY — never production files.
   - Docs (`docs-architect`, `technical-writer`) edit `docs/`, `README.md`, `CHANGELOG.md` ONLY.
3. **Single Deterministic SSOT:** Never introduce alternate persistence formats (always `.sixteen` CBOR v2 + `B.commit` WAL), alternate kernel targets (always Mainline Linux `6.12 LTS` `BOOT-CONTRACT v0.2`), or alternate core pinning (`Core 0` UI, `Core 1` IRQs/Worker/Disk, `Core 2` SPI/MIDI/DAC, `Core 3` `nohz_full=3` `audio-rt`).
4. **Resumable Milestone DAG Checkpoints:** Persist milestone progress under `.gemini/checkpoints/` (git-ignored) and advance strictly `M0 -> M1 -> M2 -> M3` only after every gate below returns exit `0`.
5. **Zero-Polling & Out-of-Tree Build Hygiene:**
   - Export `CARGO_TARGET_DIR="$HOME/builds/sp16live"` and run `ulimit -c 0` before tests, QEMU, sanitizers, or `cargo-mutants`.
   - Never run `sleep`/`ps` polling loops on background commands.

---

## 3. Mandatory Wave Exit Certification Gates (`100%` Green Before Advancing)

Every milestone (`M0`, `M1`, `M2`, `M3`) MUST obey the Anti-Weak-Testing Constitution in [`docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md`](../../../docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md) (zero mocked E2E, `10` chaos domains) and pass all `6` checks synchronously:

1. **Static Hygiene, `no_std`, Hardware Survival & `INV-FW-03` Clean-Room:**
   ```bash
   bash scripts/check-hygiene.sh
   ```
2. **Strict Format, `no_std` Core Check & Clippy Zero-Warnings:**
   ```bash
   cargo fmt --all -- --check
   cargo check -p sp16-core -p sp16-dsp -p sp16-seq -p sp16-hal-sys --no-default-features
   cargo clippy --workspace --all-targets -- -D warnings
   ```
3. **Host Unit, RT-Audit (`0` Heap Allocs) & Coverage:**
   ```bash
   ulimit -c 0 && cargo llvm-cov --workspace --lcov --output-path "$HOME/builds/sp16live/lcov.info" --summary-only
   ```
4. **ARMv7 `armhf` Cross-Compile & QEMU User-Mode Parity:**
   ```bash
   cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app
   bash scripts/verify-armhf-elf.sh "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live"
   ulimit -c 0 && qemu-arm -L /usr/arm-linux-gnueabihf "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" --self-check
   ulimit -c 0 && cargo test --target armv7-unknown-linux-gnueabihf -p sp16-core -p sp16-dsp -p sp16-hal-sys -p sp16-seq
   ```
5. **Wire-to-Glass `sp16-sim` Headless Deterministic WAV + `800×480` PNG Audit:**
   ```bash
   ulimit -c 0 && cargo run -p sp16-sim --bin sp16-sim -- --headless-smoke
   ```
   Verify simulated `800×480` PNG renders (`52+364+64 px` chrome, `>= 44×40 px` targets, 10 screens) and deterministic WAV outputs (`0` XRUNs, clickless transitions, phase-locked `16×16` Racks) match milestone `WF-*` criteria.
6. **Isolated L4 Mutation Gate (`cargo-mutants`):**
   ```bash
   ulimit -c 0 && cargo mutants --no-shuffle -p sp16-core -p sp16-seq -p sp16-model --output "$HOME/builds/sandboxes/mutants.out"
   ```
   Target `100%` mutants killed (`0` missed/unviable leakage on `UndoLog`, `AtomicFs`, `MemoryBudget`, scheduler/gate math). Update `CHANGELOG.md` (Keep a Changelog `1.1.0`) cleanly before final commit/PR.

# SP16:LIVE (`labestiaroot/sp16live`) — Project Orchestration Context

> Loaded by `/suiteorch` from `.orch/config.json` (`projectContextPath`). Keeps all SP-16/Rust/Linux-6.12 specifics inside this repository while keeping `TheOrchestratorSuite` 100% project- and language-agnostic.

## Stack & Target
- **Language:** 100% clean-slate Rust (`armv7-unknown-linux-gnueabihf`) + `libsp16_hal.a` + `libsp16_neon.a`.
- **Target OS:** Mainline Linux `6.12 LTS` ONLY (`BOOT-CONTRACT v0.2`, `apps/sp16live/`).
- **Authoritative Local SSOT:** `AGENTS.md`, `docs/00-inception/*`, and `docs/reference/*`.

## Binding Hardware & Quality Invariants
- `ZERO-FLASH`, `H-05` (`GPIO3_IO29` untouched), `ERR-11` (`GPIO5_IO05=0`), `ERR-12` (`mlockall(MCL_CURRENT)` only), `RED-09` (slave-first ALSA close), `INV-MS-BL`, `INV-MS-WDG`, `FPSCR.FZ|DN`, `0` RT allocs (`rt-audit`), `0` `unwrap`/`expect`/`panic` in prod crates, `INV-FW-03` clean-room, pure LF.
- **Persistent Top Context Bar:** Fixed 52 px top chrome across all `800×480` screens (`52+364+64 px`); screen-specific controls live in sub-bars/popups below it.
- **External Repos:** `livesp16` (`two-layer`) is READ-ONLY; `newkernel` is UNTOUCHED.

## Standard Verification Gates
1. `bash scripts/check-hygiene.sh`
2. `cargo fmt --all -- --check`
3. `cargo clippy --workspace --all-targets -- -D warnings`
4. `cargo test --workspace` (and `--features sp16-audio/rt-audit`)
5. `cargo run -p sp16-sim -- --headless-smoke --wf all`
6. `python3 scripts/visual_parity_diff.py --fail-above 9.5`

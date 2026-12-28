---
trigger: always_on
---

# `sp16live` Clean-Slate Rust Mandate & Reference Policy

## 1. 100% Clean-Slate Proprietary Rust Mandate (Zero Legacy Porting)

Build **100% original Rust crates** derived strictly from `docs/00-inception/*` SSOT contracts.
It is **STRICTLY PROHIBITED** to copy, translate, or port C/C++ functions, structs, UI state machines, legacy Rack-1 assumptions, or audio graphs from `livesp16`, `DriftOS`, or `Ember16` (`sp16-app`).

## 2. Read-Only Reference Map (Offline SSOT + Permitted External Scopes)

| Reference / Repo | Scope / Branch | Permitted Read-Only Role |
| :--- | :--- | :--- |
| `docs/reference/FULL-FORENSIC-BUGHUNT-LEDGER.md` | repo-local | Complete `66 P0` · `112 P1` · `~57 P2` verified bug ledger, `42+15` popups, `12`-subsystem `sp16-hal` delta & `10` systemic flaws (`0` regressions). |
| `docs/reference/SCREEN-COMPARISON-STOCK-V2-V3.md` | repo-local | All `91/91` stock `v1.60` `LS_L_*` layouts vs `53/45` `v2` screens + `42+15` popups -> `10` `v3` surfaces + `196/196` gallery links. |
| `docs/reference/DESIGN-TRADEOFFS-AND-UX-DECISIONS.md` | repo-local | `ADR-TWL-10` 1-hand physical controls, banned combos, `FocusContext` `11`-surface table, `FxPickerSheet`/`FX1..3`, Rust/`6.12`/NEON tradeoffs. |
| `docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md` | repo-local | Anti-Weak-Testing Constitution, `1:1` `WF-01..WF-22`/`INV-V3`/`TM-V3` matrix, `10` chaos domains, QEMU NEON & `100%` L4 `cargo-mutants`. |
| `docs/reference/visual-gallery/README.md` | repo-local | `196` clean-room PNG captures (`179` `800×480` screens/shots for `46/46` screens, `66/66` popups, `24/24` FX + `11` contact sheets + `5` media + `1` plugin) — layout ONLY; ban FX-slot overwrite, Rack-1 pinning & 3-finger chords. |
| `https://github.com/labestiaroot/livesp16` | `two-layer` | Accessible read-only UX/changelog & anti-pattern reference (alongside `LEGACY-BUGHUNT-LESSONS.md`). |
| `https://github.com/labestiaroot/newkernel` | `main` | Accessible read-only Linux `6.12 LTS` kernel, DTS, `sp16-app-init.sh`, `sp16-wdog`, `sp16-audio-irqs` & `BOOT-CONTRACT v0.2` reference. |
| `https://github.com/labestiaroot/sp16-atlas` | `main` | Accessible read-only SP-16 Unified Atlas reference (mirrored offline in `docs/reference/{hardware-atlas,hal-contract}/`). |
| `hdslave/DriftOS` & `Tristantinus/sp16-app` (**Ember16**) | **NOT accessible in `labestiaroot/*` cloud scope** | **Do NOT attempt to clone** from cloud sandboxes; use their distilled `6.12` protocol specs in `docs/reference/linux-612-ecosystem.md`. |

## 3. Plugin / MCP Usage & Offline Fallback Parity

- When `TheOrchestratorSuite` (`/suiteorch`) and `sp16-atlas` MCP plugins are installed and active in the session (including **Antigravity Remote Agent Cloud**), use them actively for orchestration governance, SoD checks, hardware/HAL queries, and `sp16_safety_preflight`.
- When any MCP server is unavailable in a sandbox, treat bundled `docs/00-inception/` and `docs/reference/` as the complete authoritative offline fallback — never guess hardware addresses, ioctls, or contracts.

## 4. Non-Negotiable Core Pillars

- **Concurrency & UI:** `16×16×16` SSOT `FocusState` (`RtFocusWord`, zero Rack-1 pinning), single unified 3-tab `FxPickerSheet` bound to selected slot `0..=2`, 1-hand ergonomics (`<= 1` modifier), `800×480` `52+364+64 px` chrome, `>= 44×40 px` targets.
- **Target & Boot:** Mainline Linux `6.12 LTS` ONLY (`armv7-unknown-linux-gnueabihf`, `BOOT-CONTRACT v0.2`, `apps/sp16live/`, `ZERO-FLASH`).
- **Hardware Survival:** `H-05` (`GPIO3_IO29` untouched), `ERR-11` (`GPIO5_IO05=0`), `ERR-12` (`mlockall(MCL_CURRENT)` only), `RED-09` slave-first ALSA close, `INV-MS-BL` (`pwm-backlight*` steps), `INV-MS-WDG` (never open `/dev/watchdog`), `FPSCR.FZ|DN` (`0x0300_0000`), 4-Core pinning (`Core 0` UI, `Core 1` Audio/SDMA IRQs + Worker/Disk, `Core 2` SPI/MIDI/DAC, `Core 3` `nohz_full=3` `audio-rt`).
- **Anti-Weak-Testing (`V3-VERIFICATION-AND-CHAOS-MATRIX.md`):** Zero mocked/placeholder E2E tests; execute `100%` Wire-to-Glass `WF-01..WF-22` (`sp16-sim` WAV + `800×480` PNG), all `10` chaos/stress domains, `rt-audit` `0` RT allocs, QEMU ARMv7 NEON parity, and `100%` L4 `cargo-mutants` killed.
- **Persistence, Safety & Hygiene:** `.sixteen` CBOR v2 + FAT32 `6`-phase `B.commit` WAL, `832 MiB` App `MemoryBudget`, zero `unwrap()`/`expect()`/`panic!()` in prod crates, pure LF, `INV-FW-03` clean-room (zero host paths, RFC 1918 IPs, keys, or deprecated legacy names).

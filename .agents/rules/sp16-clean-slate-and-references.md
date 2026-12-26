---
trigger: always_on
---

# `sp16live` Clean-Slate Rust Mandate & Reference Policy

## 1. 100% Clean-Slate Proprietary Rust Mandate (Zero Legacy Porting)

Build **100% original Rust crates** derived strictly from `docs/00-inception/*` SSOT contracts.
It is **STRICTLY PROHIBITED** to copy, translate, or port C/C++ functions, structs, UI state machines, legacy Rack-1 assumptions, or audio graphs from `livesp16`, `DriftOS`, or `Ember16` (`sp16-app`).

## 2. Read-Only External Reference Map (Design, Protocols & Anti-Patterns Only)

| Repository / Asset | Branch | Permitted Read-Only Scope |
| :--- | :--- | :--- |
| `https://github.com/labestiaroot/livesp16` | `two-layer` | Read-only UX study, changelog history, and bug anti-pattern reference alongside `docs/00-inception/LEGACY-BUGHUNT-LESSONS.md`. |
| `https://github.com/labestiaroot/newkernel` | `main` | Authoritative Mainline Linux `6.12 LTS` kernel, Device Tree, `sp16-app-init.sh`, `sp16-wdog`, `sp16-audio-irqs`, and `BOOT-CONTRACT v0.2` reference. |
| `https://github.com/hdslave/DriftOS` | `main` | Read-only Linux `6.12` ecosystem & boot contract reference. |
| `https://github.com/Tristantinus/sp16-app` (**Ember16**) | `main` | Read-only Linux `6.12` hardware protocol reference (`panel-612` `spidev` `SPI_CS_WORD` + `XREADY2`, `etnaviv`/DRM). |
| `docs/reference/visual-gallery/README.md` | repo-local | `30` clean-room `800×480` PNGs — visual proportions ONLY; never repeat v2 FX-slot overwrite, Rack-1 pinning, or 3-finger chord bugs. |

## 3. Plugin / MCP Usage & Offline Fallback Parity

- When `TheOrchestratorSuite` (`/suiteorch`) and `sp16-atlas` MCP plugins are installed and active in the session (including **Antigravity Remote Agent Cloud**), use them actively for orchestration governance, SoD checks, hardware/HAL queries, and `sp16_safety_preflight`.
- When any MCP server is unavailable in a sandbox, treat bundled `docs/00-inception/` and `docs/reference/` (`hardware-atlas/`, `hal-contract/`, `screens-and-workflows/`, `visual-gallery/`, `linux-612-ecosystem.md`) as the complete authoritative offline fallback — never guess hardware addresses, ioctls, or contracts.

## 4. Non-Negotiable Core Pillars

- **Concurrency & UI:** `16×16×16` SSOT `FocusState` (`RtFocusWord`, zero Rack-1 pinning), single unified 3-tab `FxPickerSheet` bound to selected slot `0..=2`, 1-hand ergonomics (`<= 1` modifier), `800×480` `52+364+64 px` chrome, `>= 44×40 px` targets.
- **Target & Boot:** Mainline Linux `6.12 LTS` ONLY (`armv7-unknown-linux-gnueabihf`, `BOOT-CONTRACT v0.2`, `apps/sp16live/`, `ZERO-FLASH`).
- **Hardware Survival:** `H-05` (`GPIO3_IO29` untouched), `ERR-11` (`GPIO5_IO05=0`), `ERR-12` (`mlockall(MCL_CURRENT)` only), `RED-09` slave-first ALSA close, `INV-MS-BL` (`pwm-backlight*` steps), `INV-MS-WDG` (never open `/dev/watchdog`), `FPSCR.FZ|DN` (`0x0300_0000`), 4-Core pinning (`Core 0` UI, `Core 1` Audio/SDMA IRQs + Worker/Disk, `Core 2` SPI/MIDI/DAC, `Core 3` `nohz_full=3` `audio-rt`).
- **Persistence, Safety & Hygiene:** `.sixteen` CBOR v2 + FAT32 `6`-phase `B.commit` WAL, `832 MiB` App `MemoryBudget`, zero `unwrap()`/`expect()`/`panic!()` in prod crates, pure LF, `INV-FW-03` clean-room (zero host paths, RFC 1918 IPs, keys, or deprecated legacy names).

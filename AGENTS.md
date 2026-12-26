# `labestiaroot/sp16live` — Autonomous Agent Constitution (`/suiteorch` + `/swarm` + Rust `6.12 LTS`)

Mandatory engineering constitution for **all AI agents, Leads, and subagents** working inside `labestiaroot/sp16live` (including **Antigravity Remote Agent Cloud** sessions with zero access to local workstation MCP servers).

---

## 1. Authoritative Hardware & Architecture Truth (Plugins + Offline Fallback)

Use **`TheOrchestratorSuite` (`/suiteorch`)** and **`sp16-atlas` MCP** plugins actively whenever installed and active in your session (including **Antigravity Remote Agent Cloud**) for wave SoD governance, hardware/HAL queries, and `sp16_safety_preflight`. Whenever any MCP server is absent in a cloud sandbox, rely on the bundled local SSOT (`docs/00-inception/` and `docs/reference/`) as your complete offline fallback:

1. [`docs/00-inception/SP16-HARDWARE-TRUTH-612.md`](./docs/00-inception/SP16-HARDWARE-TRUTH-612.md) — **Authoritative SP-16 Silicon & `newkernel` `6.12 LTS` Reference** (SoC, DDR3, LVDS0 timings, Triple-SSI ALSA, `XREADY2` SPI, `AD7147`, `DAC7811`, `GPIO_V2`, `etnaviv`/`kmsro`, `BOOT-CONTRACT v0.2`, thermal scale, `QRT1001` errata).
2. [`docs/00-inception/PRD-SP16LIVE-V3-RUST.md`](./docs/00-inception/PRD-SP16LIVE-V3-RUST.md) — **Frozen PRD & Pro Groovebox UX/UI Spec** (`16×16×16`, `INV-V3-01..18`, 1-hand ergonomics, `800×480` `52+364+64 px` chrome, 10 screens/sheets, `WF-01..WF-18`).
3. [`docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md`](./docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md) — **Frozen Crate DAG & Runtime Spec** (10 acyclic crates + `libsp16_hal.a` + `libsp16_neon.a`, exact Rust type contracts, 4-core pinning, `sp16-render`/`sp16-sim`, `M0–M3` roadmap).
4. [`docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) — **Frozen Hardware Survival & Crash-Safety Contract** (`ZERO-FLASH`, `H-05`, `ERR-11/12`, `RED-01/09`, `CrashGuard`, FAT32 `B.commit` WAL, `1 GiB` `MemoryBudget`, CLAP ELF32 `armhf` sandbox, STRIDE `TM-V3-01..12`, `VG-*`).
5. [`docs/00-inception/LEGACY-BUGHUNT-LESSONS.md`](./docs/00-inception/LEGACY-BUGHUNT-LESSONS.md) — **Top 15 Critical Bugs & Top 10 Systemic Design Flaws** prevented by v3 design.
6. [`docs/reference/`](./docs/reference/hardware-atlas/README.md) — **Bundled Offline Clean-Room Reference Atlas (`sp16-atlas` Offline Fallback):**
   - [`docs/reference/FULL-FORENSIC-BUGHUNT-LEDGER.md`](./docs/reference/FULL-FORENSIC-BUGHUNT-LEDGER.md) — Full `66 P0` · `112 P1` · `~57 P2` verified bug ledger, `10` systemic flaws, `42+15` popups, and `12`-subsystem `sp16-hal` `6.12` migration delta.
   - [`docs/reference/SCREEN-COMPARISON-STOCK-V2-V3.md`](./docs/reference/SCREEN-COMPARISON-STOCK-V2-V3.md) — Full `91` stock `v1.60` `LS_L_*` -> `53/45` `v2` screens + `42+15` popups -> `10` `v3` surfaces + `196/196` visual gallery cross-links.
   - [`docs/reference/DESIGN-TRADEOFFS-AND-UX-DECISIONS.md`](./docs/reference/DESIGN-TRADEOFFS-AND-UX-DECISIONS.md) — `ADR-TWL-10` 1-hand control map, eliminated combos, `FocusContext`/`RtFocusWord` 11-surface table, `FxPickerSheet`/`FX1..3`, Rust/`6.12`/`sp16-neon`/`sp16-hal` architectural tradeoffs.
   - [`docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md`](./docs/reference/V3-VERIFICATION-AND-CHAOS-MATRIX.md) — Anti-Weak-Testing Constitution, `1:1` `WF-01..18` / `INV-V3-01..18` / `TM-V3-01..12` matrix, `10`-domain chaos suite, QEMU ARMv7 NEON & `100%` L4 `cargo-mutants` gates.
   - [`docs/reference/hardware-atlas/`](./docs/reference/hardware-atlas/README.md) (`15` hardware protocol, schematics/`QRT1001`, Megasonda telemetry, service test mode, and front-panel/Prophet-6/ALSA specs).
   - [`docs/reference/hal-contract/hal-contract.json`](./docs/reference/hal-contract/hal-contract.json) & [`hal-symbols-catalog.json`](./docs/reference/hal-contract/hal-symbols-catalog.json) (`sp16-hal` C11/C++20 `144`/`10` subsystem contract & symbols).
   - [`docs/reference/screens-and-workflows/screen-and-workflow-catalog.md`](./docs/reference/screens-and-workflows/screen-and-workflow-catalog.md) (`45` unique/`53` screen records, `42` popups, `196` expanded parameters, and `WF-01..WF-18`).
   - [`docs/reference/visual-gallery/README.md`](./docs/reference/visual-gallery/README.md) (`196` clean-room `800×480` PNG captures: `11` contact sheets + `179` individual shots covering `46/46` screens, `66/66` popups, `24/24` FX visuals + `5` media + `1` plugin — visual proportions ONLY, with explicit v2 defect bans).
   - [`docs/reference/linux-612-ecosystem.md`](./docs/reference/linux-612-ecosystem.md) (`newkernel` `BOOT-CONTRACT v0.2`, Tristan's `bootmenu`, `sp16-app-init.sh`, `sp16-wdog`, `sp16-audio-irqs`, `DriftOS`, and `Ember16` `panel-612` `spidev` `SPI_CS_WORD` + `XREADY2`).

### 1.1 100% Clean-Slate Rust Mandate & Read-Only External Reference Repos

Per [`.agents/rules/sp16-clean-slate-and-references.md`](./.agents/rules/sp16-clean-slate-and-references.md), ALL Rust crates MUST be written cleanly from scratch from `docs/00-inception/*` (NEVER copy or port C/C++ code from external repos):
- **Accessible read-only (`labestiaroot/*`):** `labestiaroot/livesp16` (`two-layer`), `labestiaroot/newkernel` (`main`), and `labestiaroot/sp16-atlas` (`main`).
- **Offline-distilled ONLY (`hdslave/DriftOS`, `Tristantinus/sp16-app`):** These external repos are **NOT directly accessible from `labestiaroot/*` cloud scopes — do NOT attempt to clone them**; use their distilled `6.12` specs inside [`docs/reference/linux-612-ecosystem.md`](./docs/reference/linux-612-ecosystem.md).

**Zero Ambiguity Rule:** Never invent hardware addresses, ioctls, memory limits, UI dimensions, or persistence filenames. Read the relevant `docs/00-inception/*.md` or `docs/reference/*` anchor first and obey its single canonical SSOT choice.

---

## 2. `/suiteorch` & `/swarm` Hierarchical Orchestration & Separation of Duties (SoD)

1. **Zero-Touch Tree Topology (`L0 -> L1 -> L2`):**
   - Root Orchestrator (`L0`) and Domain Leads (`L1`: `lead-backend`, `lead-frontend`, `security-director`, `qa-chaos-director`) **NEVER** edit `crates/`, `native/`, `packaging/`, or `tests/` directly during implementation waves; they dispatch specialized `L2` workers with explicit target paths and deterministic verification commands.
2. **Strict Separation of Duties (SoD):**
   - **Production Writers (`dev-backend`, `dev-core-hardener`, `dev-frontend`, `dev-persistence`, `dev-security`):** Edit `crates/`, `native/`, and `packaging/` ONLY. **PROHIBITED** from creating or modifying integration/E2E/mutation test files in `tests/` (or workspace-level test suites) to avoid self-certification.
   - **Forensic QA (`qa-test-engineer`, `qa-coverage-auditor`, `qa-mutation-auditor`):** Edit `tests/` and verification fixtures ONLY. **PROHIBITED** from modifying production files in `crates/`, `native/`, or `packaging/`. Escalate reproducible production defects to `L1`/`L0`.
   - **Docs & Changelog (`docs-architect`, `technical-writer`):** Edit `docs/`, `README.md`, `CHANGELOG.md` (Keep a Changelog `1.1.0`), `AGENTS.md`, `.agents/rules/` ONLY.
3. **No Potemkin Quality & Real Verification Only:**
   - **PROHIBITED:** Stubbed/mocked production returns, `todo!()`, `unimplemented!()`, `unwrap()`, `expect()`, `panic!()` in non-test production crates, or static source-string tests (reading `.rs`/`.c` files with regex/`contains` instead of compiling and executing real tests).
   - **Mandatory RT Zero-Allocation Tripwire:** `sp16-audio` and `sp16-dsp` must pass tests under `rt-audit` custom global allocator checking `0` heap allocations on Core 3 RT ticks.
   - **Isolated L4 Mutation Gate:** Run `cargo-mutants` inside disposable temp directories (`$HOME/builds/sandboxes/...`, `ulimit -c 0`) targeting `100%` mutants killed on `sp16-core`, `sp16-seq`, and `sp16-model` (`UndoLog`, `AtomicFs`, `MemoryBudget`).
4. **Zero-Polling & Reactive Wakeup:** Never poll background builds/tests in `sleep` loops; await completion synchronously or via `NotificationTimeoutSeconds`.
5. **Double Deliverable (`send_message`):** Every subagent closes with `[COMPLETADO]` checklist (`file:lines`) + structured `QUÉ` / `POR QUÉ` / `EVIDENCIA` backed by actual exit codes and metrics.

---

## 3. Binding Architectural & Hardware Safety Invariants (`100%` Non-Negotiable)

| Invariant | Binding Rule |
| :--- | :--- |
| **`BOOT-CONTRACT v0.2`** | Target **Mainline Linux `6.12 LTS` ONLY** (`labestiaroot/newkernel` + Tristan's bootmenu). Bundle `apps/sp16live/` with `app.ini` (`kernel=6.12`, `exe=launch.sh`, `data=sp16live`), `launch.sh` invoking Bookworm `armhf` `lib/ld-linux-armhf.so.3`, `lib/dri/etnaviv_dri.so`, and `share/alsa/alsa.conf`. Triple: **`armv7-unknown-linux-gnueabihf`**. |
| **`ZERO-FLASH` & `INV-MS-WDG`** | NEVER open/write `/dev/mtd*`, `/dev/mtdblock*`, `/dev/ubi*`, raw `/dev/mmcblk0`, `boot0`, `boot1`, `rpmb`, `/dev/subucom_spi0.0`, `/dev/ttymxc1`, `/dev/mem`, or `/dev/watchdog` (`sp16-wdog` is sole watchdog owner). Signal exit via `/run/sp16-next` (`menu` \| `poweroff`). |
| **`H-05` & `ERR-11`** | NEVER touch `GPIO3_IO29` (pin `93`, `SABRESD_POWER_OFF`). Use `gpiochip` `GPIO_V2` named lines; hold `SEL_xDSF_THRU` (`GPIO5_IO05` pin `133`) at **`0`** permanently (`ERR-11` digital bypass only). |
| **Panel SPI & `DSX1128`** | `ECSPI1 CS1` `spidev` (`mode 1`, `1.5 MHz`, `32`-bit `swab32` + `SPI_CS_WORD` PIO, `3 ms` tick w/ bounded sleep on **Core 2** `SCHED_FIFO 90`). Prime + check `XREADY2` (`GPIO5_IO31`). Clamp `TX[1..96]` to `0..=74` (`LedLevel`), `TX[110]` to `1..=4`, `TX[119]=0xAA`, CRC-16/X-25 `[124..125]`. `POWER` = `RX[5] bit 4` active-LOW (`>= 50 ms`). `DSX1128` touch = `RX[0x2C..0x2F]` (`4`-sample `12 ms` debounce, `jumpMax=48`, affine `\|det\| >= 1e-6`). |
| **Touch Strip & `DAC7811`** | `AD7147` (`ECSPI3 CS0`, `mode 3`, `1.5 MHz`, 1 reg/CS frame; NEVER `0x40017006UL`). `DAC7811` (`ECSPI5 CS0`, `mode 1`, `1.5 MHz`, MSB-first `0x1000 \| clamp(code, 4, 3276)` + `0x0085d450` LUT + `>= 50 ms` slew). Prophet-6 DSF: `sendGain=0.5`, `returnGain=2.1672`, `180°` negate, signed ping corr (no `abs()`), `36`-sample lag metadata. |
| **Triple-SSI ALSA & `RED-09`** | Open strictly by ALSA card name (`hw:ak4458audio,0` `16ch S16_LE TDM256` slots `12/14,8/10,4/6,0/2`; `hw:ak4452audio,0` master `2ch S24_LE`; `hw:ak4452audio,1` slave `2ch S24_LE`). **NEVER `snd_pcm_link()`**, **NEVER re-rate `PLL4` (`45.1584 MHz`)**, **NEVER `alsactl restore`**. Close **slave-first (`RED-09`)**: `ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p`. |
| **RT Threading, `FPSCR` & `ERR-12`** | Create ALL RT/DSP threads via sole `spawn_rt_thread()` setting **`FPSCR.FZ \| FPSCR.DN` (`0x0300_0000` RMW)** and `>= 1 MiB` stack. Call **`mlockall(MCL_CURRENT)` ONLY** (`MCL_FUTURE` banned). ARMv7 `sp16-neon` must scrub `NaN`/`Inf`/subnormals (`0x7F80_0000` mask) before `vmaxq`/`vminq`. |
| **4-Core Pinning** | **Core 0:** UI/GLES2 `etnaviv`/Store/Net (`SCHED_OTHER`). **Core 1:** Audio/SDMA IRQs (`sp16-audio-irqs`) + lazy `ForkJoin` (`FIFO 80`) + `DiskStreamer` (`FIFO 45`) + CLAP worker. **Core 2:** Panel SPI (`FIFO 90` w/ bounded sleep) + Strip (`FIFO 70`) + MIDI (`FIFO 75`) + `DAC7811` (`FIFO 50`). **Core 3:** `nohz_full=3 rcu_nocbs=3`, `audio-rt` (`FIFO 95`), `FPSCR=0x0300_0000`, `<= 7` syscalls/block. |
| **`.sixteen` CBOR v2 & `MemoryBudget`** | Bundle `<name>.sixteen/` = `manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/` (ban `rack-*.cbor`). FAT32 `6`-phase `B.commit` WAL (`pre-read recover()` before `carry_over()`, `fsync(file+dir)`, `B.orphan-*` preserve, `>= 256 MiB` eMMC floor). Atomic CAS `MemoryBudget`: **`832 MiB` App + `192 MiB` OS = `1,024 MiB`** (`0` swap). |
| **Backlight & GPU** | NEVER touch `/sys/class/backlight/backlight*` (`INV-MS-BL`). Use DT-verified `/sys/class/backlight/pwm-backlight*/brightness` steps `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`. Release DRM master (`DRM_IOCTL_DROP_MASTER`) in `CrashGuard` and clean exit. |
| **Clean-Room (`INV-FW-03`)** | ZERO literal `dm-crypt` key names/bytes, ZERO RFC 1918 private IPs (`${SP16_IP}` or `169.254.16.16/16` only), ZERO absolute workstation host paths (`${WORKSPACE_ROOT}` / `${CARGO_TARGET_DIR}` only), ZERO deprecated legacy project names, pure LF line endings. |

---

## 4. Build Root & Cloud CI Hygiene

- Set `CARGO_TARGET_DIR="$HOME/builds/sp16live"` and `SP16_HAL_BUILD_DIR="$HOME/builds/sp16-hal"` outside the repo tree; keep `/` free of `target/`, `build/`, and crash dumps.
- Run `ulimit -c 0` before every test, sanitizer, `qemu-arm`, fuzz, or mutation run.
- Always pass `cargo clippy --workspace --all-targets -- -D warnings`, `cargo check -p sp16-core -p sp16-seq -p sp16-dsp --no-default-features`, `cargo test --workspace`, `cargo audit`, `cargo deny check`, and `armhf` cross-compile checks before closing a wave.

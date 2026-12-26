# Changelog

All notable changes to **`SP16:LIVE v3`** (`labestiaroot/sp16live`) will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0-alpha.0] - 2026-12-26

### Added
- **Wave 0 Inception & Spec-First Freeze (`V3-W0-blueprint-freeze`):**
  - Frozen Product Requirements & Pro Groovebox UX/UI Specification ([`docs/00-inception/PRD-SP16LIVE-V3-RUST.md`](./docs/00-inception/PRD-SP16LIVE-V3-RUST.md)) defining native `16×16×16` concurrency, `INV-V3-01..18`, 1-hand physical ergonomics (`<= 1` modifier), exact `800×480` persistent chrome (`52 + 364 + 64 px`), unified `FxPickerSheet`, Live Kit-Build `SampleBrowser`, and `18` measurable E2E workflows (`WF-01..WF-18`).
  - Frozen Architecture, Crate DAG, Linux `6.12 LTS` Runtime Contract & `M0–M3` Roadmap ([`docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md`](./docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md)) specifying the acyclic `10`-crate Rust workspace (`#![no_std]` core/dsp/seq, `6/10` `#![forbid(unsafe_code)]`), `2` C11 libraries (`libsp16_hal.a` `linux612` + `libsp16_neon.a`), exact `RtFocusWord(AtomicU32)` bit layout, `BOOT-CONTRACT v0.2` Bookworm `armhf` bundle (`apps/sp16live/`), 4-core pinning, `~92 KiB` RT hot loop, and `sp16-render` + `sp16-sim` damage-tracked GLES 2.0 pipeline.
  - Frozen Threat Model, Hardware Survival Contract & Crash-Safety Architecture ([`docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md)) enforcing `ZERO-FLASH`, `H-05`, `ERR-11`, `ERR-12`, `RED-01`, `RED-09`, `CrashGuard` async-signal-safe recovery, FAT32 `6`-phase `B.commit` WAL for `.sixteen` CBOR v2 (`scene-01.cbor..scene-16.cbor`), atomic `832 MiB` App + `192 MiB` OS `MemoryBudget`, `armhf` sealed-`memfd` CLAP sandbox + `ManuallyDrop` quarantine, STRIDE `TM-V3-01..12`, and verification gates `VG-*`.
  - Self-contained offline SP-16 Silicon & `newkernel` `6.12 LTS` Hardware Truth Reference ([`docs/00-inception/SP16-HARDWARE-TRUTH-612.md`](./docs/00-inception/SP16-HARDWARE-TRUTH-612.md)) consolidating `QRT1001` errata, measured silicon field notes, Triple-SSI ALSA, `etnaviv`/`kmsro`, `XREADY2` SPI, `AD7147`, `DAC7811`, `GPIO_V2`, and `BOOT-CONTRACT v0.2`.
  - Clean-room Forensic Audit Lessons ([`docs/00-inception/LEGACY-BUGHUNT-LESSONS.md`](./docs/00-inception/LEGACY-BUGHUNT-LESSONS.md)) distilling the Top 15 Critical Bugs and Top 10 Systemic Design Flaws with v3 structural prevention guarantees.
  - Self-contained Antigravity Remote Agent Cloud governance ([`AGENTS.md`](./AGENTS.md), [`.agents/rules/sp16-rust-612-constitution.md`](./.agents/rules/sp16-rust-612-constitution.md), [`.agents/rules/sp16-ecosystem-naming.md`](./.agents/rules/sp16-ecosystem-naming.md)), repository [`README.md`](./README.md), and binding [`HANDOFF.md`](./HANDOFF.md) for `M0 -> M1 -> M2 -> M3` execution.

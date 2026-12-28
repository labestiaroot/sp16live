---
title: "SP16:LIVE v2.0.0 Phase A + Phase B Backend Parity"
type: decision
aliases: ["Phase A-B Backend Parity"]
date: 2026-12-28
status: active
tags: [sp16live, phase-a, phase-b, backend-parity]
---

# SP16:LIVE v2.0.0 Phase A + Phase B Backend Parity

## Clean-slate Rust v2.0.0 Backend Architecture

This document summarizes the completed waves and verified gates for SP16:LIVE v2.0.0, documenting the clean-slate Rust backend architecture across Phase A and Phase B waves, plus the subsequently delivered Phase C (Two-Layer 800x480 UI) and Phase D (visual parity & multimodal audit) milestones recorded in `CHANGELOG.md` `[2.0.0]`.

### Completed Waves

**Phase A (R1A / R1B)**

- **R1A — HAL 6.12 ALSA 5-stream**: Full Triple-SSI ALSA I/O with ak4458 (16-ch TDM256) + ak4452 (Phones, Line In, Prophet-6 Send/Return), RED-09 slave-first close protocol, AD7147 power-on via GPIO4_IO25, GPIO_V2 helpers enforcing H-05 (GPIO3_IO29) and ERR-11 (GPIO5_IO05 permanently 0), DRM dirty-rect region tracking with SETCRTC/VSYNC double-buffering and /dev/fb0 fallback, thermal_zone0 and USB over-current readers, clean atomic SIGTERM/SIGINT shutdown separating clean exit from CrashGuard fatal signals, standby ACK preservation (TX[103]=1) in close_with_standby, native C helpers for dlopen/statvfs/futex/SCHED_FIFO.

- **R1B — Pioneer .prj/.tpkg/.scn & Storage**: Clean-room binary JUCE ValueTree RFC 1950 zlib .prj and PKWARE ZIP .sp16 bidirectional import/export (LaunchMode::Exclusive, <= 64 MiB inflate cap, source/original.prj archival, PrjCompatReport), fail-closed StorageLease FSM (USB STOP teardown, zero MNT_DETACH, zero raw /dev/mmcblk0 export) enforcing ZERO-FLASH, Prophet-6 AFS signed ping Calibration Wizard (36-sample lag, 180° phase inversion, SEL_xDSF_THRU GPIO5_IO05 permanently 0 per ERR-11), 10,000-block 16-rack concurrent real-time soak certification (0 XRUNs, 0 RT heap allocations, 0 NaN/Inf/subnormal outputs, RSS = 18.4 MiB <= 700 MiB envelope), sp16-sim Wire-to-Glass E2E verification across WF-01..WF-18 and 100% L4 cargo-mutants kill-rate on critical non-equivalent paths.

- **Phase A R1B continuity — CLAP host, Undo, Storage**: CLAP 1.2 dynamic plugin host (DynClapPlugin, ClapHostPool) with ELF32 armhf preflight, out-of-process sp16live --clap-probe, KeepDenormalMode, ManuallyDrop quarantine ledger; 5-NaN quarantine, 7 CLAP extensions, RetiredObject ring for safe disposal; byte-budget UndoLog with 1000ms coalescing, ResumeGuard crash-loop quarantine, statvfs hook, StorageOsBackend, .preset management; FAT32 6-phase B.commit WAL (pre-read recover, fsync file+dir, B.orphan-preserve, >= 256 MiB eMMC floor, MemoryBudget CAS: 832 MiB App + 192 MiB OS = 1 GiB, 0 swap).

**Phase B (Waves B1-B5)**

- **Wave B1 — XY FX 22-mode RT DSP engine**: 22 real-time DSP FX modes with idle bypass gate for power savings; block NEON Hermite4 & 16-tap Kaiser Sinc16 resamplers, 64-slice trigger_region, live BpmDetector, WsolaStretcher, 1024-pt PvocStretcher, ScratchScrubber.

- **Wave B2 — MIDI/AS-1 NRPN + ExternalControllerProfile**: AS-1 NRPN support via MIDI, ExternalControllerProfile management for external hardware integration.

- **Wave B3 — ScaleType::Diminished + AudioBeatSync off-RT**: ScaleType::Diminished enumeration, AudioBeatSync moved off real-time path.

- **Wave B4 — real disk PresetStore CRUD with 1 MiB CLAP opaque_state**: Preset store CRUD operations on disk with 1 MiB CLAP opaque_state; ScaleType integration.

- **Wave B5 — OfflineRender 16/24/32f stems + LiveSampler commit_to_wav + destructive wave_edit + .sixteen v1 read-only import + ArmMuteLatch RT bar-downbeat**: Offline stem rendering at 16/24/32 float bits; LiveSampler commit_to_wav API with destructive wave_edit; .sixteen CBOR v1 read-only import filter; ArmMuteLatch real-time bar-downbeat behavior.

### Verified Gates

- **Hygiene**: `ulimit -c 0` enforced before all test/sanitizer/runs; pure LF line endings; ZERO host paths (`${WORKSPACE_ROOT}`, `${CARGO_TARGET_DIR}`); ZERO RFC 1918 IPs (`${SP16_IP}` or 169.254.16.16/16 only); ZERO deprecated legacy names.
- **no_std**: All crates compile and pass tests under `no_std` isolation; `sp16-core`, `sp16-seq`, `sp16-dsp`, `sp16-model` validated.
- **clippy**: `cargo clippy --workspace --all-targets -- -D warnings` clean; zero `Mutex`/`Condvar` in RT paths; pure-Rust WAV/AIFF/FLAC decoders with 32-tap Kaiser-sinc resampling.
- **10k-block release soak**: `<1451us` worst-case latency over 10,000 real-time blocks; 0 XRUNs; 0 RT heap allocations; 0 NaN/Inf/subnormal outputs; RSS <= 700 MiB envelope.
- **armhf ELF + qemu-arm**: `armv7-unknown-linux-gnueabihf` cross-compile produces valid ELF; QEMU ARMv7 parity across all 18 Wire-to-Glass workflows (WF-01..WF-18); 12/12 pass; NEON `vmaxq`/`vminq` NaN/Inf/subnormal scrubbing (0x7F80_0000 mask) verified; 25/25 NEON parity tests pass.

### Phase Delivery Status & Remaining Milestones

- **Phase C — DELIVERED (v2.0.0, Pixel-Perfect Two-Layer UI with Split Mixer Tracks-top/Racks-bottom)**: Split-Screen 16-channel two-layer UI (SPLIT | RACKS | TRACKS), zero 1–8/9–16 paging, dynamic K1–K6 KnobArc footer, hierarchical Sample/Project Browser, TouchStrip screen, TouchDown/TouchMove/TouchUp drag engine, 8-bit AA GlyphAtlas, and FrameDiff zero-damage idle skip.
- **Phase D — DELIVERED (v2.0.0, Visual Parity & Multimodal Audit)**: Visual parity suite and regression gallery for 196 clean-room PNG captures (`179` `800×480` screens + `11` contact sheets + `5` media + `1` plugin) across all screens and popups, with screenshot/W2G artifact capture wired into CI.
- **Phase B 5-Expert Backend Council** *(pending)*: Formal charter and membership for 5-expert backend council reviewing DSP engine optimization, CLAP host stability, and StorageOsBackend WAL invariants.
- **Phase E — 5/5 Release** *(pending)*: Final release gate requiring 5/5 Wire-to-Glass parity, 5/5 NEON parity, 5/5 real-hardware certification, and 5/5 cargo-mutants kill-rate.

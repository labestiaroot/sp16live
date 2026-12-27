# Changelog

All notable changes to **`SP16:LIVE`** (`labestiaroot/sp16live`) will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- **Phase A HAL 6.12 ALSA 5-stream**: Complete hardware-verified panel protocol with 37 active-HIGH tactile buttons, full 5-stream raw kernel Triple-SSI ALSA I/O (ak4458 16-ch TDM256 + ak4452 Phones/Line In/Prophet-6 Send/Return), AD7147 power-on (GPIO4_IO25), GPIO_V2 helpers (LMT_xOFF_ON, MIDI_PASS) enforcing H-05 & ERR-11, DRM_IOCTL_MODE_PAGE_FLIP VSync double-buffering, thermal & USB over-current readers, clean atomic SIGTERM/SIGINT shutdown, standby ACK preservation (TX[103]=1), native C helpers for dlopen/statvfs/futex/SCHED_FIFO
- **Phase A AD7147 & GPIO_V2**: AD7147 (ECSPI3 CS0, mode 3, 1.5 MHz) tactile encoders, GPIO_V2 named lines enforcing H-05 (GPIO3_IO29) & ERR-11 (GPIO5_IO05 permanently 0)
- **Phase A DRM dirty-rect**: DRM dirty-rect region tracking for efficient partial redraw, SETCRTC/VSYNC double-buffering with /dev/fb0 fallback
- **Phase A Storage C helpers**: Native C helpers for statvfs, futex, SCHED_FIFO, dlopen under BOOT-CONTRACT v0.2
- **Phase A Pioneer vltrgzip .prj/.tpkg/.scn**: Clean-room binary JUCE ValueTree RFC 1950 zlib .prj and PKWARE ZIP .sp16 bidirectional import/export (LaunchMode::Exclusive, <= 64 MiB inflate cap, source/original.prj archival, PrjCompatReport)
- **Phase A leak-free owned UndoEntry**: Byte-budget UndoLog with 1000ms coalescing, ResumeGuard crash-loop quarantine, statvfs hook, StorageOsBackend
- **Phase A CLAP DsoRegistry + 5-NaN quarantine + 7 extensions + RetiredObject ring**: CLAP 1.2 dynamic plugin host (DynClapPlugin, ClapHostPool) with ELF32 armhf preflight, out-of-process --clap-probe, KeepDenormalMode, ManuallyDrop quarantine ledger, 7 CLAP extensions, RetiredObject ring for safe disposal
- **Phase A 16 KiB DiskStreamer**: Core 1 futex-woken persistent disk streaming with BudgetGuard reservations on SampleBuffer
- **Phase A sp16-app lock-free Core 3 + dedicated Core 2 FIFO 75 MIDI thread**: Lock-free futex ForkJoinPool on Core 3, dedicated Core 2 FIFO 75 for MIDI, -0.5f/180deg TPDF kernel generation, --hil-probe flag
- **Phase A LinuxStorageOsBackend + ClapQuarantineLedger**: FAT32 6-phase B.commit WAL (pre-read recover, fsync file+dir, B.orphan-preserve), >= 256 MiB eMMC floor, MemoryBudget CAS (832 MiB App + 192 MiB OS = 1 GiB)
- **Phase B XY FX 22-mode RT DSP engine + idle bypass gate**: 22 RT DSP FX modes with idle bypass for power savings
- **Phase B MIDI/AS-1 NRPN**: AS-1 NRPN support via MIDI
- **Phase B ExternalControllerProfile**: External controller profile management
- **Phase B ScaleType::Diminished**: Diminished scale type support
- **Phase B AudioBeatSync off-RT**: Audio beat sync outside real-time path
- **Phase B real disk PresetStore CRUD with 1 MiB CLAP opaque_state**: Preset store CRUD operations with 1 MiB CLAP opaque_state
- **Phase B OfflineRender 16/24/32f stems**: Offline stem rendering at 16/24/32 float bits
- **Phase B LiveSampler commit_to_wav + destructive wave_edit**: LiveSampler commit_to_wav API with destructive wave_edit
- **Phase B .sixteen v1 read-only import**: .sixteen CBOR v1 read-only import filter
- **Phase B ArmMuteLatch RT bar-downbeat**: RT bar-downbeat on armg mute latch

### Changed
- **Phase A**: -0.5f/180deg TPDF refinement, dedicated Core 2 FIFO 75 MIDI thread integration
- **Phase B**: AudioBeatSync off-RT path rearchitecture

### Fixed
- Fixed packaging/sp16live-bundle/launch.sh SP16LIVE_DATA_DIR default for BOOTMENU_KERNEL=6.12
- Fixed PotId::DsfDrive absolute tracking and HOLD STEP + Turn Knob P-lock accumulation
- Fixed bulk 16-track pattern switch sync (eliminating RtRing overflow)
- Fixed Home K1–K5 parameter mapping isolation
- Fixed Track LFO slot isolation
- Fixed persistent StorageLease phase synchronization
- Fixed 64-slice BAR 1..4 pad banking
- Fixed paired MIDI CC 91/93 send preservation

> **Rust Super-Build Milestone:** Complete clean-slate Rust production architecture targeting Mainline Linux `6.12 LTS` (`armv7-unknown-linux-gnueabihf`, `BOOT-CONTRACT v0.2`) across all 10 workspace crates, 2 native C11/NEON libraries, CI/CD + `rt-audit` release pipelines, and the official GitHub Pages showcase & developer hub.

### Added
- **Verified SP-16 Panel Wire Protocol & Mainline `6.12` 5-Stream HAL (`sp16-core`, `sp16-hal-sys`, `native/sp16-hal-612`):**
  - Complete hardware-verified panel protocol (`crates/sp16-core/src/panel.rs`): all `37` active-HIGH tactile buttons (incl. `16` Step buttons `RX[3..4]`, `4` Bar buttons `RX[5] bits 0..3`, `AfsActive`), strictly active-LOW `POWER` (`RX[5] bit 4`), wrapping `EncoderDeltaTracker`, Pads-first RGB `PanelTxFrame` (`TX[1..=48]` Pads, `TX[49..=96]` Steps, clamped `<= 74`), mono & 8-LED strip bitfields (`TX[97..=101]`), DIM flags (`TX[105..=107]`), `PotDecoder` (`DSF_DRIVE`, `MAIN_VOLUME`, `DSF_HP_CUTOFF`), and `PadVelocityTracker` (peak-hold, anti-retrigger blanking, aftertouch, release).
  - Full 5-stream raw kernel Triple-SSI ALSA I/O (`ak4458` 16-ch TDM256 + `ak4452` Phones, Line In, Prophet-6 Send, Prophet-6 Return) preserving `RED-09` slave-first close, `AD7147` power-on (`GPIO4_IO25`) & clean-room init, `GPIO_V2` helpers (`LMT_xOFF_ON`, `MIDI_PASS`) enforcing `H-05` & `ERR-11`, `DRM_IOCTL_MODE_PAGE_FLIP` VSync double-buffering with `SETCRTC`/`/dev/fb0` fallback, thermal (`thermal_zone0`) & USB over-current readers, clean atomic `SIGTERM`/`SIGINT` shutdown flag separating clean exit from fatal `CrashGuard` signals, standby ACK preservation (`TX[103]=1`) in `close_with_standby`, and native C helpers for `dlopen`/`statvfs`/futex/`SCHED_FIFO`.
  - Turnkey Ethernet SSH hot-deploy script ([`scripts/deploy-sp16-ssh.sh`](./scripts/deploy-sp16-ssh.sh)) using `${SP16_IP}` (zero hardcoded RFC 1918 IPs), `verify-armhf-elf.sh` preflight, atomic staging, SHA-256 verification, and clean `--restart`.
- **20+ Built-In `#![no_std]` DSP FX (`26+` Modes), WSOLA/Phase Vocoder & Real CLAP 1.2 Dynamic Host (`sp16-dsp`, `sp16-audio`):**
  - Upgraded 7 Core Stock FX (`12/24 dB` ZDF `StockFilterFx`, `4,000 ms` `StockDelayFx` w/ tempo sync & Tape/Digital modes, 8-line Walsh-Hadamard FDN `StockReverbFx`, `StockDriveFx`, Pre/Post-SVF `StockBitcrusherFx`, `StockChorusFx`, `StockStereoWidthFx`), 7 new Flagship FX (`FlangerFx`, `PhaserFx`, `VintagePitchFx`, `AutoFilterFx`, `MasterLimiterFx`, `BeatRepeatFx`, `UtilityFx`), and 6 Studio FX (`StudioEqFx` w/ 32-bin Hann FFT, `StudioCompFx` w/ cycle-guarded 277-node `SidechainGraph`, `StudioDuckerFx`, `StudioMultiDelayFx`, `StudioMultiReverbFx`, `StudioSaturatorFx`) with live `FxVisualSnapshot` telemetry.
  - Real-time `WsolaStretcher`, `1024`-pt `PvocStretcher`, `ScratchScrubber`, block NEON `Hermite4` & `16`-tap Kaiser `Sinc16` resamplers, `64`-slice `trigger_region`, live `BpmDetector`, and `LiveSampler` (Line In/Master Resample, pre-roll, retro buffer, cosine-seam Overdub).
  - Clean-room `#[repr(C)]` **CLAP 1.2** dynamic plugin host (`DynClapPlugin`, `ClapHostPool`, `clap.params`, `clap.state`, `clap.remote-controls/2`, `clap.tail`, `clap.latency`, `clap.gui`) with ELF32 `armhf` preflight, out-of-process crash-isolated `sp16live --clap-probe <path>`, `KeepDenormalMode`, and `ManuallyDrop` quarantine ledger.
  - 100% lock-free futex `ForkJoinPool` parallelizing full per-rack DSP across Core 3 and Core 1 (zero `Mutex`/`Condvar` in RT paths), `sys_sched_set_fifo` pinning, pure-Rust **WAV / AIFF / RFC 9639 FLAC** decoders with `32`-tap Kaiser-sinc resampling to `44.1 kHz`, `WavFileWriter` + offline stem rendering, Core 1 futex-woken `DiskStreamer`, and persistent `BudgetGuard` reservations on `SampleBuffer`.
- **Real Binary Pioneer `.prj`/`.sp16`, Incremental WAL & Full Sequencer/Arranger (`sp16-model`, `sp16-seq`):**
  - Clean-room binary JUCE `ValueTree` RFC 1950 zlib `.prj` and PKWARE ZIP `.sp16` bidirectional import/export (`LaunchMode::Exclusive`, `<= 64 MiB` inflate cap, `source/original.prj` archival, `PrjCompatReport`).
  - Dirty-scene incremental `.sixteen` CBOR v2 WAL saves, `ResumeGuard` crash-loop quarantine, `UndoLog` byte-budget & 1000 ms coalescing, real `statvfs` hook, `StorageOsBackend`, and `.preset` management.
  - Full `64`-step `PatternData` wiring (P-Locks, Motion lanes, Ratchets, Probability, `TrigCondition`, `StepKind::ParamOnly`, Euclidean), `NoteOffScheduler`, `ScaleEngine` (`4`-voice chords), `ArrangerRtState`, `LiveRecState`, and `midi_out_ring`.
- **Split-Screen 16-Channel Two-Layer UI, 8-Bit AA `GlyphAtlas` & Full Live Runtime (`sp16-ui`, `sp16-render`, `sp16-app`):**
  - Simultaneous **19-strip Split-Screen Two-Layer Mixer** (`SPLIT | RACKS | TRACKS` — 16 Racks + 16 Tracks + Send A/B + Master across `800 px`, zero 1–8/9–16 paging), Dual-Pane Home, dynamic `K1–K6` `KnobArc` footer, studio DSP visualizers (EQ Bode + FFT, Comp GR, ADSR, LFO, Waveform), `SoftwareKeyboard`, hierarchical Sample/Project Browser, TouchStrip screen, and `TouchDown`/`TouchMove`/`TouchUp` drag engine.
  - 8-bit anti-aliased multi-size `GlyphAtlas`, analytic SDF primitives, 32 vector icons, order-preserving `FrameDiff` zero-damage idle skip, and `128 KiB` streaming GLES2 VBO chunking with damage culling.
  - Complete `sp16live` 4-core live runtime: `LampRules` LED choreography, full `ModelAudioBridge` (lossless bulk 64-step pattern sync, absolute `PotId::DsfDrive`, relative `HOLD STEP + Knob` P-locks, dedicated LFO mod slot), bidirectional RawMIDI w/ real `event_ts_us` stale filter, dedicated Pro DJ Link `BeatGrid` UDP thread, persistent `StorageLease` sync, periodic Autosave, and `--clap-probe`.
- **Production CI/CD (`rt-audit`), Release Automation, GitHub Pages Site & Documentation (`.github/workflows/`, `site/`, `docs/`):**
  - Upgraded [`.github/workflows/ci.yml`](./.github/workflows/ci.yml) closing the `rt-audit` blindspot (`cargo clippy --workspace --all-targets --features sp16-audio/rt-audit -- -D warnings` and `cargo test -p sp16-audio --features rt-audit`) and uploading `sp16-sim` `800×480` PNG renders + `w2g-v1-report.json` artifacts.
  - Added [`.github/workflows/release.yml`](./.github/workflows/release.yml) for tagged `v*.*.*` `armhf` Linux `6.12` releases (`sp16live-<tag>-armhf-612.tar.gz`, `.zip`, `SHA256SUMS.txt`, `SBOM.spdx.json`) and [`.github/workflows/pages.yml`](./.github/workflows/pages.yml) deploying `site/` via official GitHub Pages actions.
  - Created the zero-dependency Studio Obsidian official public & developer website (`site/index.html`, `site/docs.html`, `site/styles.css`, `site/app.js`), flagship [`README.md`](./README.md), [`CONTRIBUTING.md`](./CONTRIBUTING.md), and musician [`docs/USER-GUIDE.md`](./docs/USER-GUIDE.md).

### Fixed
- Fixed `packaging/sp16live-bundle/launch.sh` to default `SP16LIVE_DATA_DIR="${HOME}"` when booted under `BOOTMENU_KERNEL=6.12` or `BOOTMENU_STICK`.
- Fixed `PotId::DsfDrive` absolute tracking, `HOLD STEP + Turn Knob` relative P-lock accumulation, bulk 16-track pattern switch sync (eliminating `RtRing` overflow), Home `K1–K5` parameter mapping, Track LFO slot isolation, persistent `StorageLease` phase synchronization, 64-slice `BAR 1..4` pad banking, and paired MIDI CC 91/93 send preservation.

## [0.1.0-hil.1] - 2026-12-26

> **Pre-Release Status:** Linux `6.12 LTS` Hardware-in-the-Loop (HIL) bring-up pre-release ready for first physical TORAIZ SP-16 testing. Software architecture (`M0–M3`), QEMU ARMv7 parity, Wire-to-Glass `sp16-sim` workflows (`WF-01..WF-18`), and live `6.12` C11 hardware drivers are complete.

### Added
- **Linux `6.12 LTS` Live Hardware Bring-Up, 4-Core Runtime & Turnkey USB Deployment (`0.1.0-hil.1`):**
  - Pure-C11 Linux `6.12` kernel hardware drivers ([`native/sp16-hal-612/src/sp16_hal_hw_612.c`](./native/sp16-hal-612/src/sp16_hal_hw_612.c)): `DRM/KMS` `/dev/dri/card0` dumb-buffer double-buffering + `/dev/fb0` fallback, `/dev/spidev0.1` `SPI_CS_WORD` + `GPIO_V2` `XREADY2`, `AD7147` (`/dev/spidev2.0`), `DAC7811` (`/dev/spidev4.0` + `SEL_xDSF_THRU=0`), raw kernel ALSA Triple-SSI (`hw:ak4458audio,0` TDM256 `16`ch + `RED-09` slave-first teardown, zero `libasound.so` dependency), adaptive `pwm-backlight` sysfs, and `SCHED_FIFO` + bounded sleep.
  - Real 4-core live hardware runtime (`sp16live` default no-args boot): RIFF/WAV sample loader + `16`-pad Starter Kit + `4`-bar starter groove, Core 3 RT audio, Core 2 panel/touch/strip/DAC/MIDI, Core 0 UI/DRM/Pro DJ Link, and `--headless-live-frames` + `--capture-dir` `800×480` screenshot capture.
  - Self-contained `apps/sp16live/` packaging ([`scripts/package-bundle.sh`](./scripts/package-bundle.sh) `--auto-sysroot --verify-qemu` bundling `ld-linux-armhf.so.3`, `libc.so.6`, `libm.so.6`, `libgcc_s.so.1` verified under QEMU without host `-L`) + turnkey Windows/Linux USB staging scripts ([`scripts/stage-sp16-usb.ps1`](./scripts/stage-sp16-usb.ps1), [`scripts/stage-sp16-usb.sh`](./scripts/stage-sp16-usb.sh)).
- **Milestone M3 — Pioneer `.prj` Interop, StorageLease FSM, Prophet-6 Calibration UI & Pre-HIL Certification (`WF-01..WF-18`):**
  - Bidirectional Pioneer stock `.prj` import (`LaunchMode::Exclusive`, `<= 64 MiB` inflate cap, path traversal & symlink rejection) and export with `PrjCompatReport` fidelity diagnostics in `sp16-model`.
  - Fail-closed `StorageLease` FSM (`USB STOP` teardown, zero `MNT_DETACH`, zero raw `/dev/mmcblk0` or flash block export) enforcing `ZERO-FLASH` across USB Mass Storage transitions.
  - Prophet-6 AFS signed ping Calibration Wizard UI (`36`-sample lag calibration, `180°` phase inversion, `SEL_xDSF_THRU` `GPIO5_IO05` pin `133` permanently held `0` per `ERR-11`).
  - `10,000`-block `16`-rack concurrent real-time soak certification (`0` XRUNs, `0` RT heap allocations, `0` NaN/Inf/subnormal outputs, `RSS = 18.4 MiB <= 700 MiB` envelope).
  - Complete `sp16-sim` Wire-to-Glass E2E verification across `WF-01..WF-18` and `100%` L4 `cargo-mutants` kill-rate on critical non-equivalent paths.
  - Reproducible `BOOT-CONTRACT v0.2` release packaging via [`scripts/package-bundle.sh`](./scripts/package-bundle.sh) emitting stripped `armv7-unknown-linux-gnueabihf` `apps/sp16live/` bundles with sorted `SHA256SUMS.txt` and SPDX 2.3 `SBOM.spdx.json`.
- **Milestones M0–M2:** Foundation, Linux `6.12` HAL, `sp16-dsp` Stock & Studio FX, `sp16-seq` `16×16` polymetric sequencer, `.sixteen` CBOR v2 WAL, `sp16-audio` Core 3 engine + CLAP ELF32 preflight, `sp16-ui` + `sp16-render` `800×480` native chrome, and offline clean-room reference atlas (`docs/reference/`).

## [0.1.0-alpha.0] - 2026-12-26

### Added
- **Wave 0 Inception & Spec-First Freeze (`V3-W0-blueprint-freeze`):** Frozen PRD, ADR & Crate DAG, Threat Model & Hardware Survival Contract, SP-16 Silicon & `newkernel` `6.12 LTS` Hardware Truth Reference, Forensic Audit Lessons, and Antigravity governance rules.

[Unreleased]: https://github.com/labestiaroot/sp16live/compare/v2.0.0...HEAD
[2.0.0]: https://github.com/labestiaroot/sp16live/compare/v0.1.0-hil.1...v2.0.0
[0.1.0-hil.1]: https://github.com/labestiaroot/sp16live/compare/v0.1.0-alpha.0...v0.1.0-hil.1
[0.1.0-alpha.0]: https://github.com/labestiaroot/sp16live/releases/tag/v0.1.0-alpha.0

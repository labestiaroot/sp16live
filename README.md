# SP16:LIVE — Standalone `16×16×16` Rust Groovebox OS for Pioneer DJ TORAIZ SP-16

[![CI](https://github.com/labestiaroot/sp16live/actions/workflows/ci.yml/badge.svg)](https://github.com/labestiaroot/sp16live/actions/workflows/ci.yml)
[![Website](https://img.shields.io/badge/docs-Official%20Website-22d3ee)](https://labestiaroot.github.io/sp16live/)
[![Target](https://img.shields.io/badge/target-Linux%206.12%20LTS%20armhf-10b981)](https://github.com/labestiaroot/newkernel)
[![Rust](https://img.shields.io/badge/rust-1.80%2B%20clean--slate-f59e0b)](./Cargo.toml)
[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue)](./LICENSE)

**SP16:LIVE** is a clean-slate **Rust** standalone groovebox operating system built specifically for the **Pioneer DJ TORAIZ SP-16** (`NXP i.MX6Quad`, `4× Cortex-A9 @ 996 MHz`, `VFPv3-D32 + NEON`, `1 GiB DDR3`, `0` swap), targeting **Mainline Linux `6.12 LTS`** ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel), **`BOOT-CONTRACT v0.2`**) with **Zero-Flash RAM Boot** — your factory Pioneer firmware stays completely untouched on internal flash.

**Current release:** `2.0.0` (Keep a Changelog `1.1.0`, SemVer).

**[Official Public Website](https://labestiaroot.github.io/sp16live/)** · **[Developer & Hardware Hub](https://labestiaroot.github.io/sp16live/docs.html)** · **[Musician User Guide](./docs/USER-GUIDE.md)** · **[Changelog](./CHANGELOG.md)** · **[Contributing](./CONTRIBUTING.md)** · **[Security](./SECURITY.md)** · **[Licensing](./LICENSING.md)** · **[Third-Party](./THIRD_PARTY.md)**

> [!IMPORTANT]
> **Independent Community Project — Non-Affiliation Disclaimer:** SP16:LIVE is an independent, open-source community project (`AGPL-3.0-only`) with **zero affiliation, endorsement, or sponsorship** from **Pioneer DJ**, **AlphaTheta Corporation**, **Sequential LLC** (Dave Smith Instruments), or any of their affiliates. *Pioneer DJ*, *TORAIZ*, *TORAIZ SP-16*, and *PRO DJ LINK* are trademarks of AlphaTheta Corporation; *Prophet-6* and *Sequential* are trademarks of Sequential LLC. All execution runs strictly in volatile RAM (**Zero-Flash**); your factory firmware is never modified. See [`LICENSING.md`](./LICENSING.md).

---

## Visual Gallery (`800×480` Native Hardware Renders)

Every UI surface is rendered at exact **`800×480`** SP-16 LCD resolution with an 8-bit anti-aliased `GlyphAtlas`, analytic SDF controls, persistent `52 px` global header, `364 px` workspace, and dynamic `64 px` `K1–K6` encoder footer — captured directly via [`sp16-sim`](./crates/sp16-sim/).

| 16-Channel Split-Screen Two-Layer Mixer (`WF-19`) | Dual-Pane Home — 16 Racks + 16 Tracks (`WF-19`) |
| :---: | :---: |
| ![16-Channel Split-Screen Two-Layer Mixer](./docs/screenshots/wf19-mixer-split.png) | ![Dual-Pane Home](./docs/screenshots/wf19-home-dual.png) |
| **4-Band Studio EQ Bode & 32-Bin Hann FFT (`WF-20`)** | **Real CLAP 1.2 `armhf` Plugin Slot (`WF-13`)** |
| ![Studio EQ and 32-Bin FFT](./docs/screenshots/wf20-fx-eq-bode.png) | ![CLAP 1.2 Plugin Slot](./docs/screenshots/wf13-clap-plugin.png) |
| **64-Step Polymetric Sequencer & Motion Curves (`WF-21`)** | **Song Arranger Visual `4×4` Rack Mask (`WF-14`)** |
| ![Polymetric Sequencer and Motion Curves](./docs/screenshots/wf21-seq-motion.png) | ![Song Arranger 4x4 Mask](./docs/screenshots/wf14-arranger-mask.png) |
| **Live Sampling, 64-Slice Slicer & Wave Editor (`WF-15`)** | **Prophet-6 Analog Filter Bus & Calibration (`WF-16`)** |
| ![Sampling and 64-Slice Wave Editor](./docs/screenshots/wf15-wave-edit.png) | ![Prophet-6 Analog Filter Bus](./docs/screenshots/wf16-prophet6-afs.png) |

See [`docs/screenshots/README.md`](./docs/screenshots/README.md) or the [Interactive Web Gallery](https://labestiaroot.github.io/sp16live/#gallery) for all rendered screens (`WF-01..WF-22`).

---

## Verified Feature Matrix

| Domain | Verified Capabilities in `sp16live` |
| :--- | :--- |
| **Concurrency** | **`16×16×16`** always-running Racks × Tracks × Patterns (`256` Tracks, `4,096` Patterns) phase-locked at `960` PPQ; Muted-Rack Zero-Cost Gating (`0%` CPU below `-90 dBFS`); per-Rack Choke Groups `1..8`; `3`-scope Pattern Launch (`ALL \| RACK \| TRK`). |
| **Audio Engine & DSP** | `64`-voice `GlobalVoicePool` (ARMv7 NEON `Hermite4` & `16`-tap Kaiser `Sinc16`), real-time **WSOLA** + **1024-pt Phase Vocoder** time-stretch, `ScratchScrubber`, ZDF `12/24 dB` SVF, AHDSR, `8`-shape tempo-synced LFOs, sparse 2D `ModMatrixGrid`, and **`20` built-in `#![no_std]` DSP FX (`26+` modes)**: `7` upgraded Core FX + `7` Flagship FX (`Flanger`, `Phaser`, `VintagePitch`, `AutoFilter`, `MasterLimiter`, `BeatRepeat`, `Utility`) + `6` Studio FX (`StudioEq` w/ `32`-bin FFT, `StudioComp` w/ cycle-guarded `277`-node `SidechainGraph`, `StudioDucker`, `StudioMultiDelay`, `StudioMultiReverb`, `StudioSaturator`). |
| **CLAP 1.2 Plugin Host** | Clean-room `#[repr(C)]` **CLAP 1.2** dynamic host (`Effects` & `Instruments`) with zero-`unsafe` ELF32 `armhf` preflight (`ET_DYN`, `EM_ARM`, `EF_ARM_ABI_FLOAT_HARD`, `<= 32 MiB`, `clap_entry`, forbidden allocator interposition check), out-of-process crash-isolated `sp16live --clap-probe`, `clap.params`/`state`/`remote-controls/2`/`tail`/`latency`, `KeepDenormalMode`, and `ManuallyDrop` quarantine (`3` overruns / `10 ms` / `5` NaNs). |
| **Prophet-6 Analog Loop** | Full 5-stream Triple-SSI ALSA (`hw:ak4458audio,0` TDM256 `16`ch + `hw:ak4452audio,0` Phones/Line In + `hw:ak4452audio,1` Prophet-6 Send/Return), hardware `DAC7811` (`>= 50 ms` slew), `0.5×` send / `-2.1672×` `180°` inverted return, signed ping lag calibration (`36`-sample offset), and `ERR-11` (`GPIO5_IO05=0`) digital bypass. |
| **Sequencer & Performance** | `1..64`-step per-track polymeter, `HOLD STEP + Turn Knob` Parameter Locks, Motion Curves, Ratchets, Probability, Trig Conditions, Micro-Timing, Swing, Euclidean rhythms, `ScaleEngine` (`4`-voice chords), Song Arranger visual `4×4` Rack Mask, Live Sampling/Resample/Overdub + `BpmDetector`, `64` transient slices (`BAR 1..4` pad banks), `5`-mode `AD7147` Touch Strip, Bidirectional DIN/USB RawMIDI, and dedicated Pro DJ Link UDP `BeatGrid` sync (`SyncGuard` `±15 BPM` + `STAGE_LOCK`). |
| **UI & Hardware Controls** | Native `800×480` `52+364+64 px` chrome, **`19`-strip Split-Screen Two-Layer Mixer** (`SPLIT \| RACKS \| TRACKS`, zero paging), Dual-Pane Home, unified `3`-tab `FxPickerSheet`, `SoftwareKeyboard`, `FrameDiff` zero-damage idle skip, all `37` active-HIGH panel buttons + active-LOW `POWER`, `EncoderDeltaTracker` + `EncoderAccel`, `PadVelocityTracker`, `PotDecoder`, and `LampRules` RGB/mono LED choreography (clamped `<= 74`). |
| **Storage, Audio & Interop** | Pure-Rust **WAV** (`U8/S16/S24/S32/F32/F64`), **AIFF/AIFC**, and **RFC 9639 FLAC** decoders with automatic `32`-tap Kaiser-sinc resampling to `44.1 kHz`, Core 1 `DiskStreamer` (`>= 60 s`), offline stem rendering, FAT32 `6`-phase `B.commit` `.sixteen` CBOR v2 WAL (dirty-scene incremental save + `ResumeGuard` + periodic Autosave), and real bidirectional binary Pioneer **`.prj` / `.sp16`** import/export (`LaunchMode::Exclusive`, `<= 64 MiB` cap, `source/original.prj` archival). |

---

## Musician Quick-Start: Zero-Flash USB Install

Prepare a FAT32 removable USB pendrive in one command. Both staging scripts verify **removable USB + FAT32 media**, refuse symlinks/Zip-Slip/raw flash devices, back up existing `Projects/`, `Samples/`, `*.sixteen`, `*.prj`, and `Plugins/` automatically before cleanup, and validate every staged file against `SHA256SUMS.txt`.

### Windows (PowerShell — e.g. USB stick on `D:\`)

```powershell
powershell -ExecutionPolicy Bypass -File scripts/stage-sp16-usb.ps1 -DriveLetter D -CleanLegacy
```

To stage Mainline `6.12 LTS` (`newkernel`) and `sp16boot` in the same run (add `-DryRun` to preview first):

```powershell
powershell -ExecutionPolicy Bypass -File scripts/stage-sp16-usb.ps1 `
  -DriveLetter D `
  -CleanLegacy `
  -NewkernelZip <path-to-newkernel-live-kernel.zip> `
  -BootmenuDir <path-to-sp16boot-dir>
```

### Linux / WSL / macOS

```sh
bash scripts/stage-sp16-usb.sh --usb-mount /mnt/sp16usb --clean-legacy
```

### Fast Ethernet SSH Developer Hot-Deploy

Deploy stripped `armhf` binaries or full `apps/sp16live/` bundles over Ethernet (`SP16_IP` or link-local `169.254.16.16`) with `verify-armhf-elf.sh` preflight, atomic staging, SHA-256 verification, and clean `SIGTERM` restart:

```sh
SP16_IP="${SP16_IP:-169.254.16.16}" bash scripts/deploy-sp16-ssh.sh \
  --binary "${CARGO_TARGET_DIR:-$HOME/builds/sp16live}/armv7-unknown-linux-gnueabihf/release/sp16live" \
  --restart
```

---

## Hardware Survival Guarantees

SP16:LIVE enforces every physical survival contract at compile time, in C11 HAL guards, in static CI hygiene (`scripts/check-hygiene.sh`), and in QEMU `sp16live --self-check`:

- **`ZERO-FLASH`:** Never opens, writes, or exports `/dev/mtd*`, `/dev/mtdblock*`, `/dev/ubi*`, raw `/dev/mmcblk0`, `boot0/boot1/rpmb`, `/dev/subucom_spi0.0`, `/dev/ttymxc1`, or `/dev/mem`.
- **`H-05` & `ERR-11`:** Never reads or writes `GPIO3_IO29` (pin `93`, hard power-off); permanently holds `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) at `0` (digital bypass only).
- **`ERR-12` & `1 GiB` Budget:** Calls `mlockall(MCL_CURRENT)` only (`MCL_FUTURE` banned); atomic CAS `MemoryBudget` enforces `832 MiB` App + `192 MiB` OS (`0` swap).
- **`RED-09` Slave-First Teardown:** Closes Triple-SSI ALSA strictly in `ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p` order; never calls `snd_pcm_link()` or `alsactl restore`.
- **`INV-MS-BL` & `INV-MS-WDG`:** Uses DT-verified `pwm-backlight*` only (never stock `/sys/class/backlight/backlight*`); never opens `/dev/watchdog` (`sp16-wdog` is sole owner); signals exit cleanly via `/run/sp16-next` (`menu` | `poweroff`).
- **`CrashGuard` & Clean `SIGTERM`:** `SIGTERM`/`SIGINT` runs clean autosave + `RED-09` + `DRM_IOCTL_DROP_MASTER` + preserves standby ACK (`TX[103]=1`). Fatal signals trigger async-signal-safe `sigaltstack` HardMute + `DROP_MASTER` + fallback to `menu`.

---

## 10-Crate Acyclic Rust + C11 Architecture

| Layer | Crate / Native Lib | Attributes | Role |
| :--- | :--- | :--- | :--- |
| **Core** | [`sp16-core`](./crates/sp16-core/) | `#![no_std]`, `#![forbid(unsafe_code)]` | Bounded IDs, `RtFocusWord`, `MemoryBudget`, 1-hand `GESTURE_RULES`, Panel SPI wire codec, `DSX1128`, Pro DJ Link, RawMIDI |
| **HAL** | [`sp16-hal-sys`](./crates/sp16-hal-sys/) + [`native/sp16-hal-612`](./native/sp16-hal-612/) | `#![no_std]` + C11 | Pure-C11 Linux `6.12` drivers (raw kernel Triple-SSI ALSA, `SPI_CS_WORD`, `GPIO_V2`, `AD7147`, `DAC7811`, `DRM/KMS` `PAGE_FLIP`, `CrashGuard`) |
| **DSP** | [`sp16-dsp`](./crates/sp16-dsp/) + [`native/sp16-neon`](./native/sp16-neon/) | `#![no_std]` + ARMv7 NEON | `20` Stock/Flagship/Studio FX, `32`-bin FFT, `277`-node `SidechainGraph`, WSOLA/PVoc, `ScratchScrubber`, Prophet-6 DSF, NaN-safe NEON kernels |
| **Sequencer** | [`sp16-seq`](./crates/sp16-seq/) | `#![no_std]`, `#![forbid(unsafe_code)]` | `960`-PPQ `16×16` polymetric sequencer, P-Locks, Motion, `ArmMuteLatch`, `NoteOffScheduler`, `ScaleEngine`, `ArrangerRtState` |
| **Model** | [`sp16-model`](./crates/sp16-model/) | `#![forbid(unsafe_code)]` | `16×16×16` `AppModel`, CBOR v2 `B.commit` WAL, binary `.prj`/`.sp16`, `UndoLog`, `StorageLease`, Presets |
| **UI** | [`sp16-ui`](./crates/sp16-ui/) | `#![forbid(unsafe_code)]` | Pure Elm/TEA `800×480` planner (Split Mixer, Dual Home, `FxPickerSheet`, Sequencer, Arranger, Wave Edit, TouchStrip, Keyboard) |
| **Audio** | [`sp16-audio`](./crates/sp16-audio/) | `#![deny(unsafe_code)]` | Core 3 RT `AudioEngine`, lock-free futex `ForkJoinPool`, real CLAP 1.2 host, WAV/AIFF/FLAC + Kaiser, Core 1 `DiskStreamer`, `rt-audit` |
| **Render** | [`sp16-render`](./crates/sp16-render/) | `#![forbid(unsafe_code)]` | `SoftwareAa` dirty-rect renderer + Inter 4.1 8-bit AA `GlyphAtlas`, SDF primitives, `32` vector icons, `FrameDiff` idle-skip, PNG encoder; presented over Linux DRM/KMS (`/dev/dri/card0`, `/dev/fb0` fallback) with no unused VBO compilation path |
| **App** | [`sp16-app`](./crates/sp16-app/) | `#![forbid(unsafe_code)]` | `sp16live` 4-core live runtime, `ModelAudioBridge`, `LampRules`, 5-stream ALSA, MIDI/Pro DJ Link, `--clap-probe`, `--self-check` |
| **Sim** | [`sp16-sim`](./crates/sp16-sim/) | `#![forbid(unsafe_code)]` | Headless Wire-to-Glass E2E simulator (`WF-01..WF-22`), `800×480` PNG + `44.1 kHz` WAV + `w2g-v1-report.json` |

---

## Build, Verification & Packaging (`x86_64` Linux / WSL2)

Always use an out-of-tree native Linux ext4 `CARGO_TARGET_DIR` and `ulimit -c 0`:

```sh
ulimit -c 0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/builds/sp16live}"

# Hygiene, format, no_std, clippy (default + rt-audit)
bash scripts/check-hygiene.sh
cargo fmt --all -- --check
cargo check -p sp16-core -p sp16-dsp -p sp16-seq -p sp16-hal-sys --no-default-features
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features sp16-audio/rt-audit -- -D warnings

# Host tests + RT zero-allocation audit + Wire-to-Glass smoke
cargo test --workspace
cargo test -p sp16-audio --features rt-audit
cargo run -p sp16-sim --bin sp16-sim -- --headless-smoke --out-dir "${CARGO_TARGET_DIR}/sim-out"

# Cross-compile for SP-16 Mainline 6.12 (armhf) & verify under QEMU
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc
export CC_armv7_unknown_linux_gnueabihf=arm-linux-gnueabihf-gcc
cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app
bash scripts/verify-armhf-elf.sh "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live"
qemu-arm -L /usr/arm-linux-gnueabihf "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" --self-check

# Stage self-contained BOOT-CONTRACT v0.2 bundle (verified under isolated QEMU + SHA256SUMS + SBOM)
bash scripts/package-bundle.sh \
  --binary "${CARGO_TARGET_DIR}/armv7-unknown-linux-gnueabihf/release/sp16live" \
  --output "${CARGO_TARGET_DIR}/release-bundle" \
  --auto-sysroot \
  --verify-qemu \
  --archive
```

---

## Documentation & Ecosystem

- **Official Website & Developer Hub:** [labestiaroot.github.io/sp16live](https://labestiaroot.github.io/sp16live/) · [docs.html](https://labestiaroot.github.io/sp16live/docs.html)
- **Musician User Guide:** [`docs/USER-GUIDE.md`](./docs/USER-GUIDE.md)
- **Contributor Guide:** [`CONTRIBUTING.md`](./CONTRIBUTING.md)
- **Changelog:** [`CHANGELOG.md`](./CHANGELOG.md)
- **Frozen Engineering Specs:** [`PRD-SP16LIVE-V3-RUST.md`](./docs/00-inception/PRD-SP16LIVE-V3-RUST.md) · [`ADR-V3-ARCHITECTURE-AND-CRATES.md`](./docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md) · [`THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) · [`SP16-HARDWARE-TRUTH-612.md`](./docs/00-inception/SP16-HARDWARE-TRUTH-612.md)
- **Canonical TORAIZ SP-16 Community Ecosystem:** **SP16:LIVE** (`labestiaroot/sp16live`), **DriftOS** (`hdslave/DriftOS`), and **Ember16 / sp16-app** (`Tristantinus/sp16-app`) — sharing Mainline Linux `6.12 LTS` ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel)) and `sp16boot` (`BOOT-CONTRACT v0.2`).

## License

Licensed under the **GNU Affero General Public License v3.0 only** ([`LICENSE`](./LICENSE)). Independent community project — not affiliated with Pioneer DJ / AlphaTheta or Sequential.

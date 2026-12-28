# Changelog

All notable changes to **`SP16:LIVE`** (`labestiaroot/sp16live`) will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- **Cartographer 1:1 Paired Parity — Ola B1, B2 & B3 (`PR #49–#58`):** Audited and closed all `livesp16 two-layer` DSP/FX/Audio (`L-11`, `L-14`, `L-17`), Domain/Model/Sequencer/Params/Presets (`L-13`, `L-16`, `L-21`, `L-22`, `L-25`), and HAL/MIDI/Platform/Surface/Sync (`L-19`, `L-20`, `L-23`, `L-27`, `L-28`) parity gaps cleanly in Rust:
  - `PR #49–#51`: Pre/Post-fader sends, 3-tap `SidechainTapPoint`, `StretchMode::MasterTempo`, `ModMatrix` `PitchBend`/`Motion`/`Ribbon` + `Override`, 2× halfband `StockDriveFx`, `StockLofiFx`, 2-band `StockEq2Fx`, `StockDelayFx` loCut/mod/spread, and zero-alloc look-ahead `StockCompFx`.
  - `PR #52, #54, #55`: Boxed `RackDspUnit` sidechain taps (`0` RT allocs) and `4 MiB` debug RT thread stack floor (`--release` ARMv7 stays `1 MiB`) restoring `100%` green `llvm-cov` CI.
  - `PR #53, #56`: `ParamRegistry`, `LockChange::{Revert,Hold,Glide,Ring}` + sparse `StepLock` / `ModelStepLock` CBOR v2, configurable `RetriggerSpeed`, full `RackModel`/`TrackModel`/`AdsrConfig`/`LfoConfig`/`SliceSettings`/`ScaleAssignConfig`/`MidiTrackConfig`/`AfsSettings` round-trip, and 36-preset `FxFactoryPreset` catalog.
  - `PR #57–#58`: `TimedHoldGuard`, `StepDebounce`, `TrackLengthAnchor`, `PadModeHoldState`, run-based `EncoderAccel`, `LampSchedule` (`10 ms` min gap / `4 Hz` heartbeat / standby resend), `Dsx1128Debouncer` `2 px` held deadband, `ThermalMonitor` `80°C/75°C` hysteresis, MIDI `PolyAftertouch`/`PitchBend`/`MidiSynthProfile`/`MidiTrackTxGen`/`DinBudget`, Pro DJ Link mixer `0x29`/`next_bar_ms`/`MasterSelectMode`, and live surface wiring (`H-05` & `BOOT-CONTRACT v0.2` enforced).
  - `PR #59–#60` (**Ola B4 Parte 1**: `L-09`, `L-10`, `L-12`, `L-15`): `AudioBeatSync` `BeatGrid` + tap-frame latency compensation + `mark_downbeat()`, `UndoLog` (`evicted_count`, `seal`, `touch`, `clear_redo`, `mark_clean_at`) + `ChangeSet`/`DirtyChunks`, `TouchCalibration::is_plausible_against` + `compose`, `XyTrackGroup::{All,Output,GroupA,GroupB}` + centralized `governor` DSP/idle-sleep thresholds, `TelemetrySnapshot` JSON `/tmp` atomic + USB stick handoff + `read_proc_rss_kb()`, `StandbyHandoff` checked-persist receipt (exit `76`), `MachinePrefsStore`, `PadResponse` curves/trim + `RelativeEncoderMode`, and `StripLive` `no_std` observer.
  - `PR #61–#62` (**Ola B4 Parte 2**: `L-24`, `L-26`, `L-29` — **100% Backend Parity Complete**): CLAP 8-slot remote controls (`CLAP_REMOTE_CONTROLS_PER_PAGE=8`, `remote_control_slot_for`), `BundledPresets` + `PresetRef`, `BeatTracker` `no_std` state machine (`Searching`/`Locked`/`Holding`), safe `ProjectStore` (`list`/`rename`/`duplicate`/`.trash` quarantine), extended `XyFxParams`, `SampleLibrary` metadata index (`wav_kit.rs`), and reactive `sp16-ui::view_models` (`PluginScreenState`, `MixerView`, `DeviceMatrixView`, `SceneManagerView`, `TransportView`, `FeedsView`).
  - `PR #64–#67` (**Ola C**: `L-06 resources`, `L-18 src/gui` — **100% UI/UX & Floating Popups Parity**): Split Mixer certified **Tracks-on-Top / Racks-on-Bottom**, XY FX Perform readout cards & Advanced options panel (`GROUP`, `REV`, `LIM`, `LOOP`/`SPEED`, `REL`), musician-facing footer rail (`K1–K6` without dev `FOCUS` prefix), 6 new compact floating modal popups (`PitchRangePopup`, `InputSourcesPopup`, `MidiChannelsPopup`, `AdsrSettingPopup`, `LfoSettingPopup`, `LfoShapePickerPopup`) + multi-mode `CopyTarget` (`Scene`/`all_scenes`/`include_seq`), MIDI Track 6-card CC banks, CLAP 6+2 shift remote controls & `PG`/`PRESETS`/`SELECT`/`BYPASS` header, and 16-scale 4×4 `ScalePickerPopup` (visually verified via `sp16-sim` PNGs).
  - `PR #68` (**Ola D Parte 1**: Chaos, Concurrency & Adversarial Fuzz Suite + Stuck-Hold Watchdog Fix): Added real executable chaos/concurrency/fuzz suites across `sp16-core` (`ola_d_chaos_and_fuzz`: 1,200 malformed/bad-CRC panel SPI frames & rapid multi-modifier chords, 16-thread `RtFocusWord` contention, 256 adversarial MIDI whole-vs-bytewise streams, 256 malformed Pro DJ Link packets + `SyncGuard` flood), `sp16-model` (`ola_d_cbor_prj_fuzz`: 128 CBOR bit-flips/truncations/indefinite-length/depth-65+ bombs, Pioneer `.prj` ZIP path-traversal & inflate-bomb rejection), and `sp16-audio` (`ola_d_rt_chaos_and_fuzz`: 10,000-event threaded `AudioEngine` command burst, 64 corrupt WAV/AIFF/FLAC buffers, 512-block FX NaN/Inf scrubbing); fixed real stuck-hold watchdog re-arming bug in `TimedHoldGuard::update` caught by `d1_04`.
  - `PR #69–#70` (**Ola D Parte 2a**: Coverage Surge — `sp16-core`, `sp16-hal-sys`, `sp16-render`): Added 37 real behavioral tests (`ola_d_core_coverage` 10/10 covering `params.rs` registry, `xy_fx`, `lamp_rules`, `midi`, `panel`, `touch`; `ola_d_hal_coverage` 22/22 covering AD7147, DAC7811, H-05 GPIO, backlight, CrashGuard, thermal & ALSA contracts; `ola_d_render_coverage` 5/5 covering `frame_diff`, `pro`, `gles2` batching, and `font_atlas`) with zero workspace clippy warnings.
  - `PR #71` (**Ola D Parte 2b**: Coverage Surge — `sp16-model`, `sp16-audio`): Added 21 real behavioral tests (`ola_d_model_coverage` 7/7 covering `.sixteen` 6-phase WAL recovery, `ProjectStore`, `sync`, `prefs`, `presets`, `storage_lease`, `clap`, `prophet6`; `ola_d_audio_coverage` 14/14 covering `router`, `rt_ring`, `live_sampler`, `offline_render`, `governor`, `fork_join`).
  - `PR #72` (**Ola D Parte 2c**: Coverage Surge — `sp16-app`, `sp16-sim` & Offload Config): Added 40 real behavioral tests (`ola_d_app_coverage` 33/33 covering `hil_probe`, `lifecycle`, `self_check`, `wav_kit`, `telemetry_log`; `ola_d_sim_coverage` 7/7 covering `smoke` headless PNG/WAV/report runner, CLI parsing, `wav`, `m1`/`m2`/`m3`/`w3`) and updated `suiteorch.config.json` to block all `nemotron` models by substring.
  - `PR #73–#74`: Refreshed all 14 `800×480` `wf*.png` screenshots in `docs/screenshots/` and `site/assets/screenshots/` from Ola C/D `sp16-sim` (`Deploy GitHub Pages` `SUCCESS`), and added full `WorkflowScope::All` (`WF-01..WF-22`) sim coverage + `gles2` `compile_pro` exhaustive coverage (`sp16-render` -> `90.48%`).
  - `PR #75` (**Ola D Parte 3**: Clean-Slate Rust Audio DSP & Pioneer `.prj` Interop Golden Suites): Added 14 deterministic bit-exact (`fnv64_hash`) Audio DSP & Routing golden tests (`ola_d_audio_golden_suite`: all 14 `StockFxKind::ALL`, SVF & EQ2 at 44.1/48 kHz, Drive/Lofi, Compressor/Limiter/Ducker sidechain, Delay impulse tail, Chorus/Flanger/Phaser modulation, Reverb wet/dry, Main/Out34/56/78/Send/Cue routing) and 6 Pioneer `.prj` Interop golden round-trip tests (`ola_d_interop_golden_suite`: `basic`, `full`, `legacy`, `lfo`, `midi`, `observed`).
  - `PR #76` (**Ola E**: CI Parity & Hardening Gates): Upgraded `.github/workflows/ci.yml` with per-crate deduplicated LCOV coverage summary (`$GITHUB_STEP_SUMMARY`) + workspace floor gate, explicit Audio DSP & Pioneer `.prj` Interop Golden Suite step, and `--wf all` full 22-workflow smoke enforcement; upgraded `.github/workflows/nightly-hardening.yml` with release Chaos, Concurrency, Fuzz & Golden sweep.
  - `PR #77` (**Ola D L-40**: `sp16-app/src/live.rs` Behavioral Coverage): Added `crates/sp16-app/src/ola_d_live_coverage.rs` (12/12 tests) covering `map_fx_descriptor` (all stock/studio/plugin/unknown IDs), `apply_fx_slot_direct`, `sync_fx_slot_diff`, `ModelAudioBridge`, `sync_full_model_to_engine`, `AudioControlChannel`, `apply_core2_event`, `sync_storage_lease_phase`, `touch_strip_target_command` + `dispatch_ui_touch_strip`, `PanelGestureState`, MIDI encoding/filtering/pacing, `TpdfDither` + TDM16/S24 packers, and telemetry/net helpers.
  - `PR #78` (**Ola D L-40**: `sp16-hal-sys` & `sp16-model` Coverage Expansion): Expanded `ola_d_hal_coverage` (25/25 tests covering `sys_statvfs`, futex, `hw_backlight_set_step` guard, `hw_read_thermal_millic`, `hw_alsa_parse_cards_buf`, H-05/ERR-11 GPIO guards, `sys_usb_gadget_set_lun`, `write_next_target`, `CrashGuard`) and `ola_d_model_coverage` (10/10 tests covering full 16-rack `.sixteen` incremental save + `samples/`/`plugins/`/`source/` carry-over, 5-phase `FaultHook` WAL recovery, `import_v1_bundle_readonly`, legacy `rack-*.cbor` ban, and CBOR/SHA-256 tamper rejection).
  - `PR #79` (**Ola D L-40**: `sp16-audio` Coverage Expansion & Golden Mute Determinism): Made `golden_gain_and_mixer_unity_pan_mute` deterministically trigger before muting with 8-block fade-out settle (14/14 PASS), and expanded `ola_d_audio_coverage` (17/17 tests covering `sample_io` WAV Pcm16/Pcm24/Float32 + `WavFileWriter` + `resample_kaiser_sinc` + 80-bit AIFF + FLAC CRC, `fx_pool` `DelayBufferPool`/`FxSlotProcessor`/`StudioFxKind`/`BusFxSlot`, and `AudioEngine` `RtCommand` routes/stretch/Prophet-6/solo/mute).
  - `PR #80` (**Ola D L-40**: `sp16-sim` `render_parity_suite` & CLI Coverage): Expanded `crates/sp16-sim/src/ola_d_sim_coverage.rs` (10/10 tests) exercising `smoke::render_parity_suite` (full parity screen/popup PNG verification), `verify_png_bytes` error branches, `parse_soak_blocks`, `parse_cli_args`, and `print_usage`.
  - `PR #81` (**Ola D L-40**: Surgical `sp16-hal-sys` & `sp16-model` Coverage): Added `HwDisplay`/`HwPanel`/`HwStrip`/`HwDac`/`HwAlsa` forbidden-device & open-validation guards in `ola_d_hal_coverage` (26/26) and surgical `ScaleType::ALL`, `As1Param::ALL`, `FxSlotTarget` round-trip, `ZlibZipError` `Display`, and rich `midi_profile` + `pro_dj_link` + 12-field `adsr` CBOR round-trip tests in `ola_d_model_coverage` (11/11).
  - `PR #82` (**Ola D L-40**: `sp16-model` ValueTree Binary `.prj`, Prophet-6 Calibration & Preset/Project Coverage): Added 3 surgical behavioral tests (`+522` lines, `14/14` PASS) in `ola_d_model_coverage.rs` covering binary ValueTree `.prj` `Step`/`StepData` import (velocity, probability, microOffset, ratchet, pitch, gate, conditions, p-locks, motion lanes), Prophet-6 calibration + Arranger + XY FX CBOR round-trip, and `PresetError`/factory/storage-lease helpers.
  - `PR #83` (**Ola D L-40**: `sp16-app` Surgical `live`/`wav_kit`/`main` Behavioral Coverage): Added `+1,025` lines of surgical behavioral tests across `crates/sp16-app/src/ola_d_live_coverage.rs`, `wav_kit.rs`, and `main.rs` (`161/161` PASS, `0` clippy warnings) covering `load_browser_selection_into_audio`, `finish_live_preset_save_as`, `apply_live_tempo_feedback`, `execute_offline_render_inner`, `discover_eth0_ipv4`, `handle_ui_effects`, `rescan_clap_plugins_with_quarantine`, `index_dir_recursive`, `parse_compound_args`, and `print_usage`.
  - `PR #84` (**Ola D L-40**: `sp16-audio` Surgical AIFF/FLAC, `LiveSampler`, CLAP, `FxPool`, `RtRing` & `AudioEngine` Coverage): Added `+1,933` lines of surgical behavioral tests in `crates/sp16-audio/tests/ola_d_audio_coverage.rs` (`26/26` PASS, `0` clippy warnings) covering synthetic valid/malformed AIFF/AIFC & FLAC (CONSTANT/VERBATIM/FIXED/LPC, stereo assignments, Rice/Rice2, header/CRC errors), `LiveSampler` (`commit_to_wav`, `with_sample_rate`, `reset`, `analyze`), CLAP callback pumping & `reset_all`, `FxPool` clone + modulated params, `RtRing` Debug/retired objects, and `AudioEngine` evicted note-offs + focused FX visual fallback.
  - `PR #85` (**Ola D L-40**: `sp16-model` Massive CBOR v2/v1, `AppStore` Coalescing/Undo-Redo & Subsystem Coverage): Added `+3,978` lines of surgical behavioral tests in `crates/sp16-model/tests/ola_d_model_coverage.rs` (`23/23` PASS, `0` clippy warnings) covering `OfflineRenderConfig`, full-field track/arranger/CLAP/manifest CBOR v2 & v1 decode/error matrices, `AppStore::try_coalesce` & full `dispatch`/`undo`/`redo` coverage, `delete_project_bundle`, `BundleError`/`StorageLeaseError` `Display`, `ContextSheet`, and `MachinePrefsStore`.
- **Cartographer 100% File-by-File Audit — Ola A (`PR #33–#47`):** Audited all 10 Rust crates plus `native/`, `packaging/`, `scripts/`, `.github/` CI workflows, and `site/`, closing `130+` verified defects across RT/DSP/model/UI/sim behavior, hardware-safety guards, packaging/CI hygiene, and documentation parity.
- **Floating Live Modal Architecture (`PR #1–#5`, mirror of `livesp16/two-layer` `pop-*` / `rt-*`):**
  - `SoftwareKeyboard` + `RENAME TRACK` floating modal over dimmed live screen with 8 quick-tags (`KICK..FX`) and bottom-docked QWERTY (`OVERLAY (Keyboard)` RGB delta `17.2 -> 8.2`).
  - `FxPickerSheet` floating modal over dimmed live screen with 5×3 custom geometric vector-icon FX card grid (`OVERLAY (FX Picker)` vs `pop-fx-select.png` delta `14.6`).
  - `SampleBrowser` floating console overlay + `PresetBrowserPopup` (`rt-preset-browser.png`) + `ProjectModalPopup` 2×5 action cards (`proj-main.png`) + `BpmQuantizePopup` (`pop-bpm-quantize.png`) + `ScalePickerPopup` (`pop-scale-type.png`) + `SidechainSourcePopup` + `TouchStripParamPopup` + `ConfirmDialogPopup` + non-blocking `Toast` banner.
  - Wired live popups end-to-end into `sp16-app/src/live.rs` (`SelectSidechainSource` → `RtCommand`, `Load/SavePreset` → `PresetStore`, `TapTempo`/`AdjustBpm`) and exposed `AUDIO BEAT SYNC`, `TELEMETRY LOG`, and `DISK STREAM` cleanly in `UTILITY`.
- **USB/SSH Live Telemetry Logger (`crates/sp16-app/src/telemetry_log.rs`)**: 100% clean-slate safe Rust (`#![forbid(unsafe_code)]`) bounded non-blocking SPSC telemetry channel (`0` RT allocations on Core 3) draining off-RT into rotating JSONL files (`sp16live-0.jsonl..sp16live-4.jsonl`, `2 MiB × 5` cap) under `$BOOTMENU_STICK/sp16live/logs/` or `--telemetry-dir`, strict `ZERO-FLASH` path validator, fail-closed read-only/unmounted handling, atomic CrashGuard `crash-<ts>.log` dumps, and live SSH `--telemetry-stdout` streaming.
- **Physical SP-16 Hardware Input Exploitation (`/sp16-atlas`)**:
  - `parse_panel_rx_pots` + `PanelPotHysteresis` (`>= 4 LSB` deadband) decoding `RX[0x26..0x2B]` Prophet-6 `DSF_DRIVE`, `DSF_HP_CUTOFF`, and `MAIN_VOLUME` analog pots.
  - `dispatch_pad_aftertouch_or_noteoff` routing pad `NoteOff` release and polyphonic pressure/aftertouch modulation into RT voices and mod sources.
  - `ControlId::{RackPrev, RackNext, ModeBtn, UndoBtn, RedoBtn, SaveBtn}` wired end-to-end in `dispatch_panel_gesture`.
- **Floating Popup Suite Expansion (`PR #7`, wired in `PR #8`)**: Added Copy Target, Track Type, Slice Grid, Motion Parameter, and Progress floating popups with live touch flow, UI-01 K-column reset fixes, and 3 additional parity captures.
- **Test Parity Surge (`PR #12–#18`, `+17,113` LOC):** Raised workspace `llvm-cov` line/region coverage from `80.54%` to `84.74%+` with exhaustive behavioral suites across DSP, UI/parity, audio/model, render/seq/core, and app runtime:
  - `PR #12`: 24-FX / 22-XYFX DSP matrix plus all-screens/popups/visualizers UI snapshot suite (`+2` DSP reset fixes).
  - `PR #13`: Exhaustive `UiMsg` & Sampling behavior suite (`msg.rs 46% -> 87.3%`, `sampling.rs 78% -> 96.1%`, `sp16-ui ~94.5%`).
  - `PR #15–#18`: Exhaustive `AudioEngine`/voice/sample_io/`DiskStreamer`/FX pool/CLAP, rasterizer/scales/chords/live-rec/SPI/MIDI/ProDJLink, AudioEngine RtCommand/Bundle WAL, and live/wav_kit/Pioneer `.prj`/`.sp16` ZIP suites (all RT suites pass under `rt-audit` with `0` allocations on Core 3 ticks).
- **PR #19 Deep-Audit Closure (`MID-03`, `MOD-02`, `PDJ-03`):**
  - `MID-03`: Core 2 MIDI OUT now drains, orders by intra-block `sample_offset`, and paces distinct offsets via `hw_sleep_us` (`<= 1,451 us` per 64-frame block) so Clock/NoteOn/NoteOff/CC/SPP preserve sample-accurate timing spacing, with deterministic pacing unit tests.
  - `MOD-02`: Replaced 1-byte placeholder `MemoryBudget` reservations with truthful long-lived preallocated pool footprints (`Ui 4 MiB`, `Fx 12 MiB`, `Clap 8 MiB`, `Undo 8 MiB`, `Core 8 MiB`, `Import 4 MiB`) inside the `832 MiB` App ceiling, leaving headroom for `SamplePool` + dynamic CLAP loads.
  - `PDJ-03`: Pro DJ Link KeepAlive now sends to the directed subnet broadcast address derived from `eth0` IP + netmask (`169.254.16.16/16 -> 169.254.255.255`, `255.255.255.255` fallback) alongside `255.255.255.255`, with pure `/proc/net/route` netmask and directed-broadcast unit tests; no `unsafe` added (`#![forbid(unsafe_code)]` intact).
- **Nightly Hardening & Governance Docs**: Added `.github/workflows/nightly-hardening.yml` (hygiene, 16-rack `rt-audit` soak, ARMv7 QEMU NEON, `cargo-audit`), `SECURITY.md`, `LICENSING.md`, `THIRD_PARTY.md`, and prominent Legal/Trademark non-affiliation disclaimers across `README.md`, `site/docs.html`, and `docs/USER-GUIDE.md`.
- **Wave-2/Wave-3 Audit Closure (`PR #20–#29`):**
  - `PR #20`: Header active-pill exclusivity, live XY FX X/Y readout cards, Buses label dedup, and Sequencer/Motion toolbar polish.
  - `PR #21`: TrackMenu BAR clamp, Sampling STOP/status polish, and CLAP ABI exhaustive unit tests.
  - `PR #22`: Exhaustive Studio FX (EQ/Comp/Delay/Reverb/Limiter/Sidechain) and `sp16-hal-sys` 6.12 safety suites.
  - `PR #23`: Hygiene-safe HAL watchdog test cleanup.
  - `PR #24`: Deep bundle WAL/v1 migration and voice/sample_io/DiskStreamer edge suites.
  - `PR #25`: Arranger RT continuity/jump, TouchStrip UI + `User1`/`User2` multi-target routing, Preset delete/rename, ConfirmDialog flow, and RenderAudio navigation.
  - `PR #26`: Final six Wave-2 wiring items — Arranger `SHIFT+TAP` per-rack pattern cycling (G-11), independent audio beat-sync toggle with real detected-BPM/lock readout (G-14), honest `BUFFER SIZE SAVED · APPLIES ON NEXT START` toast (G-13), and Project modal selected-entry subtitle with prev/next cursor navigation + Save-As Package keyboard binding + import/export path toasts (G-05/G-07/G-08).
  - `PR #27`: Exhaustive `live.rs` unit coverage for `handle_ui_effects`, project browser, storage lease FSM, Pro DJ Link, and thermal telemetry.
  - `PR #28`: Wave-3 deep audit fixes (F1–F4, F6–F10, F12) across RT/audio/model/app plus `DiskStreamer` CI de-flake.
  - `PR #29`: Final Wave-3 audit closure — F5 tie lookahead now extends only across unconditional 100%-probability Tie steps (conditional/probabilistic ties defer to emitted-step `extend_track_due`), and F11 `ArmMuteLatch` live staging now syncs from `ModelAudioBridge::sync_diff` to Core 3 RT for quantized bar-boundary atomic mute commits.

### Changed
- **Mirror-Parity `800×480` UI Overhaul (Waves UI-1..UI-7 & Passes 1..12)**: Reworked `HOME` (Dual-Pane `16 Racks 4×4` + `16 Tracks 4×4`), `MIXER` (`Tracks`/`Racks`/`Split` `16T` top + `16R` bottom + `S-A/S-B/MST` + clean `MIXER AFS`), `BUSES (19)` (`16×3` matrix), `XY FX`, `TRACK MENU`, `DEVICE FX` (`Studio EQ` Bode hero + subtle FFT, `Studio Comp` Transfer/History/Meters, `Tape Delay` timeline + MIX), `MOD` (`ADSR`, `LFO` 3-col), `SEQUENCER 1..16`, `SAMPLING` (`AUTO TRIM/NORMALIZE/Z-CROSS` + real 44.1k waveform), `SONG ARRANGER` (right-edge `MST` stereo VU), and `UTILITY` (floating console frame with left-rail vector icons).
- **UI Parity & Hardware Hardening (`PR #6`, `PR #10`, `PR #11`)**:
  - `PR #6`: Added Studio EQ/Comp/Delay mode chips and accurate Utility settings counts across all 7 tabs.
  - `PR #10`: Hardened SPI active-LOW panel input and RGB banks, surface gesture combos, RT playhead/MIDI SPP handling, Pro DJ Link sync, and telemetry logging.
  - `PR #11`: Polished Mixer toolbar pills and selected-strip dB/peak contrast, audited all 7 Utility tabs for musician-facing copy and zero text overlap, exposed `TRANSPORT RX`/`TRANSPORT TX` MIDI toggles, and audited all 24 FX visualizers for clean hierarchy and legibility.
- **Production Musician UX Scrub**: Removed developer/hardware debug strings (`PIN 133: 0 (DIGITAL SEND/RET)`, `gainTest`, `NO ABS()`, `PWM 0xF8`, `MEASURE`) from musician-facing screens.

### Fixed
- **Core Forensic Audit & UI Regression Fixes (`PR #8`, `PR #9`)**:
  - `PR #8`: Fixed UI-01 K-column resets and wired the expanded floating popup suite end-to-end.
  - `PR #9`: Applied deep forensic audit fixes (`MOD-01` P0 WAL plus `AUD-01..04/07`, `SEQ-01..03`, and `MOD-03`).
- **RT Motion, ADSR, Tie, Micro-Timing & Pioneer `.prj` Fixes (`PR #14`)**: Restored motion-lane RT modulation, curved/`0 ms` ADSR envelopes, Tie sustain, micro-timing scale, empty-length `.prj` handling, and 16-pad flash behavior with dedicated regression tests.
- **GitHub Actions CI & GitHub Pages**: Made `prodjlink_eth0_discovery` runner-IP agnostic for Azure `10.x` runners, added `libstdc++6-armhf-cross` to the `BOOT-CONTRACT v0.2` bundle job, and enabled GitHub Pages workflow deployment (`https://labestiaroot.github.io/sp16live/`).

## [2.0.0] - 2026-12-27

> Comprehensive clean-slate Rust `2.0.0` release for Pioneer DJ TORAIZ SP-16 on Mainline Linux `6.12 LTS` (`BOOT-CONTRACT v0.2`, `armv7-unknown-linux-gnueabihf`). Phases A–D deliver HAL/runtime hardening, DSP/interop feature parity, pixel-perfect 800x480 UI, and deterministic visual/W2G certification.
>
> **Rust Super-Build Milestone:** Complete clean-slate Rust production architecture targeting Mainline Linux `6.12 LTS` (`armv7-unknown-linux-gnueabihf`, `BOOT-CONTRACT v0.2`) across all 10 workspace crates, 2 native C11/NEON libraries, CI/CD + `rt-audit` release pipelines, and the official GitHub Pages showcase & developer hub.

### Added

#### Phase A — HAL 6.12, Core 3 RT, CLAP Runtime & `.prj` Import
- **HAL 6.12 ALSA 5-stream + panel protocol**: Hardware-verified 37 active-HIGH tactile buttons, 5-stream raw kernel Triple-SSI ALSA I/O (`hw:ak4458audio,0` 16-ch TDM256 + `hw:ak4452audio,0` Phones/Line In + `hw:ak4452audio,1` Prophet-6 Send/Return), AD7147 power-on (`GPIO4_IO25`), GPIO_V2 helpers (`LMT_xOFF_ON`, `MIDI_PASS`) enforcing `H-05` & `ERR-11`, DRM `PAGE_FLIP` VSync double-buffering with `/dev/fb0` fallback, thermal & USB over-current readers, clean atomic `SIGTERM`/`SIGINT` shutdown, standby ACK preservation (`TX[103]=1`), and native C helpers for `dlopen`/`statvfs`/futex/`SCHED_FIFO`.
- **AD7147 & GPIO_V2 hardening**: `ECSPI3 CS0` (mode 3, 1.5 MHz) touch-strip init, named-line GPIO_V2 control, permanent `SEL_xDSF_THRU` (`GPIO5_IO05`) digital-bypass guard.
- **DRM dirty-rect / double-buffer path**: Damage-aware partial redraw tracking, `SETCRTC`/VSYNC double-buffering, and safe `/dev/fb0` fallback.
- **Storage OS backend + crash-safe WAL**: `LinuxStorageOsBackend` + `statvfs` floor checks, FAT32 6-phase `B.commit` WAL (`recover()` before `carry_over()`, `fsync(file+dir)`, `B.orphan-*` preservation, `>= 256 MiB` eMMC floor), `MemoryBudget` CAS (`832 MiB App + 192 MiB OS = 1 GiB`).
- **Pioneer `.prj`/`.tpkg`/`.scn` interop (`"vltrgzip"`)**: Clean-room binary JUCE ValueTree RFC 1950 zlib `.prj` and PKWARE ZIP `.sp16` bidirectional import/export (`LaunchMode::Exclusive`, `<= 64 MiB` inflate cap, `source/original.prj` archival, `PrjCompatReport`).
- **Leak-free owned `UndoEntry` + `ResumeGuard`**: Byte-budget `UndoLog` with 1000 ms coalescing, crash-loop quarantine, and storage-backend hook integration.
- **CLAP 1.2 dynamic host runtime**: `DsoRegistry`/`DynClapPlugin`/`ClapHostPool`, ELF32 `armhf` preflight, out-of-process `--clap-probe`, `KeepDenormalMode`, 5-NaN quarantine + `10 ms` hard overrun guard, 7 extension surfaces, and `RetiredObject` ring for safe deferred disposal.
- **16 KiB `DiskStreamer`**: Core 1 futex-woken persistent streaming with `BudgetGuard` reservations on `SampleBuffer`.
- **Core 3 lock-free RT + Core 2 MIDI isolation**: Lock-free futex `ForkJoinPool` on Core 3, dedicated Core 2 `FIFO 75` MIDI thread, `-0.5f/180deg` TPDF kernel generation, `--hil-probe` runtime flag.

#### Phase B — DSP/Sequencer/Interop Feature Expansion (22-mode XY FX, MIDI/AS-1, Render)
- **XY FX 22-mode RT DSP engine + idle bypass gate**: 22 RT DSP FX modes with zero-cost idle bypass.
- **MIDI / AS-1 NRPN + external controller profiles**: AS-1 NRPN handling and `ExternalControllerProfile` management.
- **Scale & harmony**: `ScaleType::Diminished` support.
- **Audio beat sync (off-RT)**: Off-real-time beat-sync analysis path.
- **PresetStore CRUD**: Real disk-backed preset CRUD with 1 MiB CLAP `opaque_state` payload support.
- **OfflineRender stems**: Offline stem rendering at 16/24/32-bit float.
- **LiveSampler / wave editing**: `commit_to_wav` plus destructive wave-edit operations.
- **`.sixteen` v1 compatibility**: Read-only `.sixteen` CBOR v1 import filter.
- **Sequencer RT timing**: `ArmMuteLatch` RT bar-downbeat handling.

#### Phase C — Two-Layer Pixel-Perfect UI (800x480, 52+364+64 px)
- **Two-Layer chrome**: 2-row global header, borderless `K1..K6` footer, persistent `52+364+64 px` layout.
- **Split Mixer**: 16 Tracks top / 16 Racks bottom with `S-A`/`S-B`/`MST`, Buses 19, XY FX, and 24 FX visualizers.
- **Core performance screens**: Track Menu 7, MOD, Sampling/Slice, Song/Project, Utility Hub + 15 subpages, and modal overlays.
- **Display/render stack**: 8-bit AA `GlyphAtlas`, analytic SDF controls, 32 vector icons, `FrameDiff` zero-damage idle skip, and `128 KiB` streaming GLES2 VBO damage culling (no false GPU claims beyond `etnaviv`/DRM-KMS renderer path).

#### Phase D — Visual Parity & Multimodal Audit
- **23-screen visual parity suite**: Deterministic `sp16-sim` 800x480 captures for parity review.
- **Multimodal audit evidence pack**: Screenshot/W2G artifact capture wired into CI for regression review.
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

### Changed
- **Phase A**: `-0.5f/180deg` TPDF refinement and dedicated Core 2 `FIFO 75` MIDI thread integration.
- **Phase B**: `AudioBeatSync` moved to an off-RT architecture.
- **CI/CD hardening**: `ci.yml` runs release `rt-audit` soak (`m3_soak_16rack_rt_audit`) plus workspace `rt-audit` tests, `cargo deny check`, hygiene, and QEMU ARMv7 parity; `release.yml` gates packaging on clippy + workspace `rt-audit` tests + `sp16-sim --headless-smoke`; `mutation.yml` sets `ulimit -c 0`; `pages.yml` verifies referenced screenshot assets exist and are non-empty.

### Fixed
- Fixed `packaging/sp16live-bundle/launch.sh` `SP16LIVE_DATA_DIR` default for `BOOTMENU_KERNEL=6.12` (defaults to `${HOME}` when booted under `BOOTMENU_KERNEL=6.12` or `BOOTMENU_STICK`).
- Fixed `PotId::DsfDrive` absolute tracking and `HOLD STEP + Turn Knob` P-lock accumulation.
- Fixed bulk 16-track pattern switch sync (eliminating `RtRing` overflow).
- Fixed Home `K1–K5` parameter mapping isolation.
- Fixed Track LFO slot isolation.
- Fixed persistent `StorageLease` phase synchronization.
- Fixed 64-slice `BAR 1..4` pad banking.
- Fixed paired MIDI CC 91/93 send preservation.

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

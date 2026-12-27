# SP16:LIVE — Musician User Guide

Welcome to **SP16:LIVE**, the standalone **`16×16×16`** Rust groovebox operating system for your **Pioneer DJ TORAIZ SP-16** running **Mainline Linux `6.12 LTS`** cleanly from RAM.

> **Version:** 2.0.0  
> **Display/render backend (honest):** `SoftwareAa` dirty-rect renderer + Inter 4.1 8-bit AA atlas over Linux DRM/KMS (`/dev/dri/card0`, `/dev/fb0` fallback). No unused VBO compilation path is claimed as active.  
> **Disclaimer:** Independent open-source community project (`AGPL-3.0-only`). Not affiliated with, endorsed by, or sponsored by Pioneer DJ, AlphaTheta Corporation, or Sequential LLC. See [`LICENSING.md`](../LICENSING.md).

---

## 1. Booting, Saving & Powering Off Safely (`ZERO-FLASH`)

- **Zero-Flash Boot:** Plug your staged FAT32 USB stick (`apps/sp16live/`) into the TORAIZ SP-16 and select **SP16:LIVE v3** in `sp16boot`. Factory Pioneer firmware on internal flash is never touched; unplug the USB stick and reboot anytime to return to stock firmware.
- **Safe Power-Off / Return to Bootmenu:** Hold the physical **`POWER`** button for **`>= 1.5 s`** to open the **`PowerSheet`**. Choose **Return to Menu** (writes `/run/sp16-next=menu`) or **Power Off** (writes `/run/sp16-next=poweroff` and commits panel standby ACK `TX[103]=1`). Before exiting, SP16:LIVE automatically saves your project and tears down audio codecs cleanly (`RED-09`).
- **Safe USB Eject (`USB STOP`):** Press the physical **`USB STOP`** button to flush and release open project/sample handles cleanly via the fail-closed `StorageLease` FSM before removing your USB drive.

---

## 2. Physical Controls & 1-Hand Ergonomics

SP16:LIVE eliminates awkward 3-finger chords: every shortcut uses **at most 1 modifier** (`SHIFT` or a single mode button).

| Control | Tap Action | `SHIFT +` Action |
| :--- | :--- | :--- |
| **`HOME`** | Jump immediately to **Home** (zero hidden timers) | Open **Utility / Settings** |
| **`SCENE`** | Toggle **Rack Layer** (`R01..R16` on pads) | Open **Split-Screen 16-Ch Mixer** |
| **`TRACK`** | Toggle **Silent Track Select** (`pads_silent`) | Open **Track View** (Sound + FX1..3) |
| **`PATTERN`** | Open **64-Step Sequencer** | Toggle **Polymeter Mode** |
| **`MUTE`** | Toggle **Mute Mode** (pads mute Tracks/Racks) | Toggle **Arm-Mute Latch** (stage drops for bar boundary) |
| **`SLICE`** | Toggle **64-Slice Pad Mode** (`BAR 1..4` banks) | Open **Wave / Slice Editor** |
| **`SCALE`** | Toggle **Chromatic / Scale & 4-Voice Chord Mode** | Open **Scale & Chord Editor** |
| **`BACK`** | Navigate back / dismiss sheet | **Global Undo** (transactional `UndoLog`) |
| **`Selector Push`** | Confirm / select focused item | Open **Context Action Sheet** (copy/paste/clear/duplicate) |
| **`K1–K6` Encoders** | Adjust bottom-strip parameters (velocity-accelerated) | **Fine-Tune** (`1×` precision) · **`SHIFT + Tap`** resets param to default |
| **`PLAY`** | Play / Pause transport | Restart from Bar 1 Beat 1 |
| **`STOP`** | Stop transport | **Global Panic** (all notes off + silence tails) |
| **`REC`** | Arm Live Recording | Arm Motion Automation Recording |
| **`STRIP MODE` / `HOLD`** | Cycle 5 Touch Strip modes / Toggle Strip Hold | Open Strip Assign Sheet / Reset Strip Hold |
| **`AFS ACTIVE`** | Toggle Dave Smith **Prophet-6 Analog Filter** | Open Prophet-6 Routing & Calibration Sheet |

### Quick Hold Gestures
- **`HOLD SCENE + Pad 1..16`:** Focus Rack `R01..R16` immediately.
- **`HOLD TRACK + Pad 1..16`:** Focus Track `T01..T16` inside the active Rack.
- **`HOLD PATTERN + Step 1..16`:** Queue Pattern `P01..P16` (using active launch scope `ALL | RACK | TRK`).
- **`HOLD STEP + Turn K1..K6`:** Record or adjust per-step **Parameter Locks** smoothly (hold `SHIFT` for fine `0.5%` steps).
- **`HOLD BACK` (during Live Rec):** Erase recorded hits for held pads.

---

## 3. Dual-Pane Home & 16-Channel Split-Screen Mixer

- **Dual-Pane Home:** Displays all **16 Racks** (`4×4`, left) and all **16 Tracks** of the focused Rack (`4×4`, right) simultaneously with live VU overlays. Under `PadMode::Mute`, both Rack tiles and Track tiles mute symmetrically.
- **19-Strip Split-Screen Two-Layer Mixer (`SHIFT + SCENE`):** Switch views between **`SPLIT`**, **`RACKS`**, and **`TRACKS`**. In `SPLIT` mode, all **16 Racks** (top deck), all **16 Tracks** (bottom deck), and full-height **`SEND A`**, **`SEND B`**, and **`MASTER`** strips fit across `800 px` simultaneously with **zero 1–8 / 9–16 bank paging**. Drag any fader directly on the touchscreen or turn `K1–K6`.
- **Output Routing:** Route any Track or Rack to `MAIN`, `OUT 3/4`, `OUT 5/6`, `OUT 7/8`, or `CUE` (Phones) over the hardware 16-channel TDM256 bus and AK4452 headphone DAC.
- **Arm-Mute Latch (`SHIFT + MUTE`):** Tap multiple Racks or Tracks to stage pending mute/unmute flips; every staged change commits atomically on the next bar downbeat.

---

## 4. Track Sound Design, 20+ DSP FX & CLAP 1.2 Plugins

Each of the 256 Tracks features:
- **Sampler & Time-Stretch:** 64-voice global pool with ARMv7 NEON `Hermite4` and `16`-tap Kaiser `Sinc16` interpolation, real-time **WSOLA** and **1024-pt Phase Vocoder** time-stretch, `ScratchScrubber`, Reverse, Loop, and `64` slice regions.
- **Shaping & Modulation:** `12/24 dB` zero-delay feedback SVF filter, **AHDSR** envelope, tempo-synced **8-shape LFO**, and a **2D ModMatrix** (Velocity, Aftertouch, Touch Strip, Envelope, LFO -> Pitch, Cutoff, Resonance, Level, Pan, FX).
- **3 Independent Track Insert Slots (`FX1`, `FX2`, `FX3`) + Rack Bus + Send A/B + Master:** Tap any slot to open the unified 3-tab **`FxPickerSheet`** (`STOCK | STUDIO | CLAP`). Reordering FX slots performs a clickless `441`-sample equal-power crossfade.
  - **14 Stock & Flagship FX:** Filter (`12/24 dB`), `4,000 ms` Tape/Digital Delay, 8-Line FDN Reverb, Drive, Pre/Post-SVF Bitcrusher, Chorus, Stereo Width, Flanger, 6-Stage Phaser, Vintage Pitch (`10`-bit μ-law), Auto-Filter, Look-Ahead Master Limiter, Beat Repeat, Utility (Bass-Mono + Phase/Correlation).
  - **6 Studio FX:** 4-Band Parametric **Studio EQ** (with live `32`-bin Hann FFT), **Studio Compressor** (with cycle-guarded external sidechain across all `277` mixer nodes & GR history), **Studio Ducker**, **Multi-Tap Ping-Pong Delay**, **Multi-Reverb** (Room/Plate/Hall), and **Saturator** (Tape/Tube/Foldback).
- **CLAP 1.2 `armhf` Plugins:** Drop compiled `armhf` `.clap` effects or instruments into `Plugins/` on your USB drive and run **Rescan CLAP Plugins** in Utility/FxPicker. SP16:LIVE safely probes plugins out-of-process (`--clap-probe`), maps `clap.remote-controls/2` directly to `K1–K6`, and automatically bypasses/quarantines misbehaving plugins to clean dry audio without crashing your set.

---

## 5. 64-Step Polymetric Sequencer & Song Arranger

- **Per-Track Polymeter (`1..64` steps):** Each Track can run an independent step length while staying locked to the `960` PPQ master clock. Use **`BAR 1..4`** physical keys to jump between steps `1–16`, `17–32`, `33–48`, and `49–64`.
- **Expressive Step Tools:** Parameter Locks (`HOLD STEP + Turn Knob`), Motion Automation lanes, Ratchets, Probability (`0–100%`), Trig Conditions (`1:2`, `Fill`, etc.), Micro-Timing offsets, Swing, and Euclidean pattern generation.
- **Scale & 4-Voice Chords (`SCALE`):** Play pitched samples or CLAP instruments across musical scales and 4-voice chord pads.
- **Song Arranger:** Sequence song sections with a live visual **`4×4` Rack Activation Mask** (toggling which of the 16 concurrent Racks play in each section) and quantized bar transitions.

---

## 6. Sampling, 64-Slice Slicer & Audio Formats

- **Multi-Format Sample Loading:** Load **WAV** (`U8/S16/S24/S32/F32/F64`), **AIFF/AIFC**, and **FLAC** files directly from USB or eMMC via the hierarchical **Sample Browser** with live audio preview. Non-44.1 kHz files are automatically resampled via a `32`-tap Kaiser-windowed sinc filter. Long stems (`>= 60 s`) stream directly from storage via Core 1 `DiskStreamer` while resident samples track against the atomic `832 MiB` `MemoryBudget`.
- **Live Sampling & Resampling:** Capture from hardware **Line In** or **Master Resample** with threshold trigger, pre-roll, quantized bar capture, retrospective buffer, cosine-seam **Overdub**, and live **BPM Detection**.
- **Wave Editor & 64-Slice Banks:** Inspect real `256`-bin PCM waveforms with zero-crossing snap, auto-slice up to `64` transients (triggered across pads `1–16` using **`BAR 1..4`** to switch slice banks `1–16`, `17–32`, `33–48`, `49–64`), and apply Trim, Normalize, Fade In/Out, Reverse, or Resample.

---

## 7. Prophet-6 Analog Filter, Touch Strip, MIDI & Pro DJ Link

- **Prophet-6 Analog Filter (`AFS ACTIVE`):** Route the Master bus or a focused Rack/Track through the real Dave Smith Prophet-6 analog filter loop (`DAC7811` CV control + `DSF DRIVE` & `DSF HP CUTOFF` hardware pots). Run the built-in **Signed Ping Calibration Wizard** (`SHIFT + AFS ACTIVE` -> `Calibrate`) to verify the `36`-sample hardware loop lag and `180°` phase alignment.
- **5-Mode Touch Strip:** Press **`STRIP MODE`** to cycle **`Pitch`**, **`Repeat`**, **`Scratch`**, **`User 1`**, and **`User 2`**, with 8-LED strip feedback and latching **`STRIP HOLD`**.
- **Bidirectional DIN & USB-B MIDI:** Plug-and-play hotplug scanning (`/dev/snd/midiC*D*`) routing Note On/Off, CC (including paired Send A/B on CC 91/93), Program Change, Clock (24 PPQN), Start/Stop/Continue, and SPP.
- **Pro DJ Link Sync:** Connect Ethernet to Pioneer CDJs/mixers on UDP `50000..50002` for automatic **BPM + Beat-Grid phase steering** protected by `SyncGuard` (`±15 BPM` sanity cap and `STAGE_LOCK`).

---

## 8. Projects, Autosave & Pioneer `.prj` / `.sp16` Interop

- **`.sixteen` CBOR v2 Bundles:** Projects save incrementally (`scene-01..16.cbor`) using a crash-safe 6-phase FAT32 `B.commit` Write-Ahead Log with periodic background Autosave (every 60 s idle / 5 min playing).
- **Pioneer `.prj` & `.sp16` Compatibility:** Import existing Pioneer TORAIZ SP-16 `.prj` and `.sp16` projects directly (archived untouched inside `source/original.prj`, defaulting to `LaunchMode::Exclusive` to preserve original scene behavior) or export back to `.prj` / `.sp16` with a compatibility report.
- **Offline Stem Export:** Render Master mix or isolated Rack/Track stems cleanly to 16-bit, 24-bit, or 32-bit float WAV files.

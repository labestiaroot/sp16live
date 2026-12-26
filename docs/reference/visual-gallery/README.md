# Clean-Room Visual & Layout Reference Gallery (`30` `800×480` PNGs)

> **Visual & Layout Reference ONLY — Do NOT port v2 C++ UI code or v2 UX defects.**
>
> Build **`sp16-ui`** and **`sp16-render`** cleanly from scratch in idiomatic Rust (`crates/sp16-ui`, `crates/sp16-render`) obeying [`PRD-SP16LIVE-V3-RUST.md`](../../00-inception/PRD-SP16LIVE-V3-RUST.md) (`52 + 364 + 64 px` chrome, `>= 44×40 px` resistive touch targets, `16×16` SSOT `FocusState`). These `30` captures show the visual proportions, meter idioms, waveform/slice readability, FX layout density, and hardware plugin page conventions — **never** repeat the v2 UX defects listed below.

---

## Mandatory v2 Defects Eliminated in v3

1. **`pop-fx-select.png` -> Unified 3-Tab `FxPickerSheet` Bound to Exact Slot `0..=2`:**
   In v2, `pop-fx-select.png` fragmented FX selection and risked silently targeting Slot 1 instead of the caller's selected slot. In v3, there MUST be **ONE** unified `FxPickerSheet` (`[STOCK]` | `[STUDIO]` | `[PLUGIN]` tabs + category filters) explicitly bound to the caller's selected `FxTarget` (`Track(r, t, slot 0..=2)` | `Rack(r, slot 0..=2)` | `SendA(slot 0..=2)` | `SendB(slot 0..=2)` | `Master(slot 0..=3)`).
2. **`core-home-rack-focused.png` / `sceneview.png` -> SSOT `FocusState` Across `16×16` Racks & Tracks:**
   v2 suffered from Rack-1 pinning across hardware pads, step LEDs, and sample audition (`LEGACY-BUGHUNT-LESSONS.md`). v3 MUST enforce a single atomic SSOT `FocusState` (`RtFocusWord`: `focused_rack: 0..=15`, `focused_track: 0..=15`, `focused_pattern: 0..=15`) so physical pads, RGB step LEDs, `K1–K6` encoders, and audition triggers ALWAYS follow the focused rack & track — never pinned to Rack 1.
3. **Zero Awkward 3-Finger Chords (`1`-Hand Ergonomics + `>= 44×40 px` Targets):**
   v2 physical shortcuts such as `HOLD SCENE + PAD N + PAD M` and cramped legacy controls are strictly **banned** in v3. Every action completes 1-handed (`<= 1` modifier key), all resistive touch controls stay `>= 44×40 px` inside the `800×480` (`52 px` Header + `364 px` Body + `64 px` Footer) layout, and physical `HOME` exits immediately in `<= 1` frame.

---

## Grouped Gallery Index (`30` PNG Captures)

### 1. Home & `16×16` Racks (`4` files)
- [`manual/core-home-global.png`](./manual/core-home-global.png) — Global 16-Rack / Home overview tiles (`800×480` proportions)
- [`manual/core-home-rack-focused.png`](./manual/core-home-rack-focused.png) — Single focused Rack 4×4 pad grid (`FocusState` SSOT target — eliminate v2 Rack-1 pinning)
- [`media/sceneview.png`](./media/sceneview.png) — Rack / Pattern overview capture (`FocusState` & `PadMode` parity reference)
- [`manual/track-menu-sample.png`](./manual/track-menu-sample.png) — Track home/menu entry layout & parameter rail proportions

### 2. Mixer, Buses & Prophet-6 AFS (`6` files)
- [`manual/core-mixer-racks.png`](./manual/core-mixer-racks.png) — Top-level Mixer (`[RACKS 1-16]` faders & live stereo VU meters)
- [`manual/core-mixer-tracks.png`](./manual/core-mixer-tracks.png) — Track-level Mixer (`[Rxx · TRACKS]` channel strips, pan, sends)
- [`media/mixer-racks.png`](./media/mixer-racks.png) — Alternate `[RACKS 1-16]` mixer capture
- [`media/mixer-tracks.png`](./media/mixer-tracks.png) — Alternate `[Rxx · TRACKS]` mixer capture
- [`manual/core-buses-racks.png`](./manual/core-buses-racks.png) — Rack-to-Master/Send bus routing matrix
- [`manual/core-buses-tracks.png`](./manual/core-buses-tracks.png) — Track bus routing & pre/post send visualization
- [`manual/core-buses-outputs.png`](./manual/core-buses-outputs.png) — Physical output pair assignment (`AK4458` OUT 1/2 .. OUT 7/8 & Send routes)
- [`manual/mixer-afs.png`](./manual/mixer-afs.png) — Prophet-6 Analog Filter (AFS) Drive/Cutoff/Resonance panel (v3 adds exclusive owner arbitration modal)

### 3. Track, Sampler, Playback, Slice & Modulation (`7` files)
- [`media/sampler-editor.png`](./media/sampler-editor.png) — Sampling capture & waveform trim/normalize view (`LINE IN` / Resample)
- [`manual/mod-playback.png`](./manual/mod-playback.png) — Sample playback waveform, start/loop/length markers, pitch & stretch controls
- [`manual/mod-set-slice.png`](./manual/mod-set-slice.png) — Transient / grid slice marker editor (`0..63` slices)
- [`manual/mod-amp-envelope.png`](./manual/mod-amp-envelope.png) — AHDSR amplitude envelope curve & velocity scaling view
- [`manual/mod-lfo.png`](./manual/mod-lfo.png) — LFO waveform, rate/sync, phase, depth & modulation target view
- [`manual/mod-sequence.png`](./manual/mod-sequence.png) — Step sequencer grid, per-step locks, offset & retrigger inspector

### 4. Device Chain, Effects & XY-FX (`8` files)
- [`media/deviceview.png`](./media/deviceview.png) — Combined device/FX view proportions
- [`manual/core-device-fx-trk.png`](./manual/core-device-fx-trk.png) — Track/Device FX chain layout (`v3` normalizes strictly to `[SRC]->[ADSR]->[LFO]->[FX1]->[FX2]->[FX3]`)
- [`manual/pop-fx-select.png`](./manual/pop-fx-select.png) — Legacy FX picker popup (**anti-pattern:** replace with unified 3-tab `FxPickerSheet` targeting exact slot `0..=2`)
- [`manual/core-xyfx.png`](./manual/core-xyfx.png) — Touch-pad XY-FX performance surface & macro axis bindings
- [`manual/fx-studioEq.png`](./manual/fx-studioEq.png) — Parametric Studio EQ + live FFT spectrum overlay
- [`manual/fx-studioComp.png`](./manual/fx-studioComp.png) — Studio Compressor + threshold/ratio/gain-reduction metering
- [`manual/fx-ducker.png`](./manual/fx-ducker.png) — Sidechain Ducker envelope curve & source bus routing
- [`manual/fx-multiDelay.png`](./manual/fx-multiDelay.png) — Multi-Tap Synced Delay feedback/filter/stereo spread layout

### 5. Arranger & Utility (`3` files)
- [`manual/core-arranger.png`](./manual/core-arranger.png) — Song Arranger row table (`v3` replaces raw `uint16` rack mask text with visual `4×4` Rack tiles)
- [`manual/util-chmap-in.png`](./manual/util-chmap-in.png) — MIDI In channel mapping table
- [`manual/util-display.png`](./manual/util-display.png) — Display brightness (`5` hardware steps) & touch calibration utility menu

### 6. External CLAP Plugin Page Template (`1` file)
- [`plugins/template-synth-page.png`](./plugins/template-synth-page.png) — `sp16plugins` hardware-sized `800×480` CLAP synth remote-controls & `K1–K6` knob footer template

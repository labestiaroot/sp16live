# SP16:LIVE Native `800×480` Hardware Screenshots

This directory holds deterministic `800×480` native framebuffer PNG renders captured directly from `sp16-ui` + `sp16-render` via the Wire-to-Glass simulator (`sp16-sim`).

## Regenerating Locally

```sh
ulimit -c 0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/builds/sp16live}"
cargo run -p sp16-sim --bin sp16-sim -- --headless-smoke --out-dir docs/screenshots
```

## Canonical Showcase Captures

- `wf19-mixer-split.png` — 16-Channel Split-Screen Two-Layer Mixer (19 strips across `800 px`, zero paging)
- `wf19-home-dual.png` — Dual-Pane Home (`16` Racks + `16` Tracks simultaneous)
- `wf20-fx-eq-bode.png` — 4-Band Studio EQ Bode Plot & 32-Bin Hann FFT
- `wf20-fx-comp-gr.png` — Studio Compressor & Sidechain Gain-Reduction History
- `wf20-adsr-lfo.png` — Track AHDSR Envelope, LFO & 2D ModMatrix
- `wf06-fx-picker.png` — Unified 3-Tab `FxPickerSheet` (`STOCK | STUDIO | CLAP`)
- `wf13-clap-plugin.png` — Real CLAP 1.2 `armhf` Plugin Slot (`K1–K6` remote controls)
- `wf21-seq-motion.png` — 64-Step Polymetric Sequencer, P-Locks & Motion Curves
- `wf14-arranger-mask.png` — Song Arranger Visual `4×4` Rack Mask
- `wf15-wave-edit.png` — Live Sampling, 64-Slice Transient Slicer & Wave Editor
- `wf16-prophet6-afs.png` — Prophet-6 Analog Filter Bus & Signed Ping Calibration
- `wf22-touchstrip.png` — 5-Mode `AD7147` Touch Strip
- `wf22-browser-kb.png` — Hierarchical Sample Browser & Software Keyboard
- `wf11-arm-mute.png` — Live Arm-Mute Latch (`SHIFT + MUTE`)

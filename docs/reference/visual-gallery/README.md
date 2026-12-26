# Clean-Room Visual & Layout Reference Gallery (`196` PNGs · `46/46` Screens · `66/66` Popups · `24/24` FX)

> **Visual & Layout Reference ONLY — Do NOT port v2 C++ UI code or v2 UX defects.**
>
> Build **`sp16-ui`** and **`sp16-render`** cleanly from scratch in idiomatic Rust (`crates/sp16-ui`, `crates/sp16-render`) obeying [`PRD-SP16LIVE-V3-RUST.md`](../../00-inception/PRD-SP16LIVE-V3-RUST.md) (`52 + 364 + 64 px` chrome, `>= 44×40 px` resistive touch targets, `16×16` SSOT `FocusState`). This complete `196`-PNG capture suite (**`11` Master Contact Sheets + `179` individual `800×480` captures + `5` media + `1` plugin template**) preserves exact visual proportions, meter idioms, waveform/slice readability, and icon/glyph atlases — **never** repeat the v2 UX defects listed below.

- **Machine-Readable Gallery Manifests:** [`catalog.json`](./catalog.json) (`46` screens, `66` popups, `24` FX specs) · [`audit-manifest.json`](./audit-manifest.json) (`800×480`, sheet-to-shot manifest)

---

## Mandatory v2 Defects Eliminated in v3

1. **`pop-fx-select.png` vs `pop-fx-plugin-select.png` vs `openChainSelectGrid` -> ONE Unified 3-Tab `FxPickerSheet` Bound to Selected Slot `0..=2`:**
   In v2, FX selection fractured across tabbed `fx.select`, bare `fx.pluginSelect`, and `EffectPanel::openChainSelectGrid` (missing tabs/icons/`OFF`, defaulting to Slot 1). In v3, enforce **ONE** unified `FxPickerSheet` (`[STOCK]` | `[STUDIO]` | `[PLUGIN]` tabs + category filters) strictly bound to the selected `FxTarget` slot `0..=2` (`Track`, `Rack`, `SendA/B`, `Master`).
2. **`core-home-rack-focused.png` / `sceneview.png` -> SSOT `FocusState` Across `16×16` Racks & Tracks:**
   v2 suffered from Rack-1 pinning (`previewRack` split-brain across pads, step LEDs, `ContextBar`, and sample audition). v3 enforces a single atomic `FocusState` (`RtFocusWord`: `focused_rack`, `focused_track`, `focused_pattern`) across UI, inputs, and `audio-rt` — never pinned to Rack 1.
3. **`1280×768 × 0.625` Sub-`44 px` Hitboxes & 3-Finger Chords Banned:**
   Legacy `DeviceMatrix` (`10–17.5 px` rows/bypass cells), `StatusRow` (`17.5 px` pills), and `Caption` (`8.12 px` text) came from scaling `1280×768` by `0.625×`. v3 uses native `1:1` `800×480` layout (`>= 44×40 px` targets, `>= 13/15/18 px` fonts) and strict 1-hand ergonomics (`<= 1` modifier, `0` 3-finger chords like `HOLD SCENE + PAD N + PAD M`, `SHIFT + Tap K-col` param reset).

---

## Part 1 — `11` Master Audit Contact Sheets (`sheets/`) — Scan Domains at a Glance

| Sheet | Domain Title | Shots Covered | Link |
| :---: | :--- | :---: | :--- |
| **01** | 01 / CORE PERFORMANCE, BUSES MATRIX & MIXER (800x480) | 16 | [`sheets/sheet-01-core-performance.png`](./sheets/sheet-01-core-performance.png) |
| **02** | 02 / TRACK MENU (ALL 7 STATES, 800x480) | 7 | [`sheets/sheet-02-track-menu-variants.png`](./sheets/sheet-02-track-menu-variants.png) |
| **03** | 03 / ALL 13 TRACK MODULE SCREENS & SAMPLING (800x480) | 15 | [`sheets/sheet-03-track-modules-and-sampling.png`](./sheets/sheet-03-track-modules-and-sampling.png) |
| **04** | 04 / PROJECT, RENDER & UTILITY HUB + 8 CATEGORIES (800x480) | 14 | [`sheets/sheet-04-project-and-utility-hub.png`](./sheets/sheet-04-project-and-utility-hub.png) |
| **05** | 05 / UTILITY SUB-PAGES (800x480) | 9 | [`sheets/sheet-05-utility-subpages.png`](./sheets/sheet-05-utility-subpages.png) |
| **06** | 06 / POPUPS-1 & REGISTERED OVERLAYS (800x480) | 23 | [`sheets/sheet-06-popups-1.png`](./sheets/sheet-06-popups-1.png) |
| **07** | 07 / POPUPS-2 & REGISTERED OVERLAYS (800x480) | 21 (+22 Ducker slot variants in screens/) | [`sheets/sheet-07-popups-2.png`](./sheets/sheet-07-popups-2.png) |
| **08** | 08 / RUNTIME MODALS, DIALOGS, KEYBOARD, PROGRESS & TOASTS (800x480) | 16 | [`sheets/sheet-08-runtime-modals-toasts.png`](./sheets/sheet-08-runtime-modals-toasts.png) |
| **09** | 09 / ALL 24 FX VISUALS (EFFECTPANEL, 800x480) | 24 | [`sheets/sheet-09-fx-visuals.png`](./sheets/sheet-09-fx-visuals.png) |
| **10** | 10 / BARS & CHROME ATLAS (FULL + CROPPED 1:1/2x COMPARISONS) | 10 | [`sheets/sheet-10-bars-and-chrome-atlas.png`](./sheets/sheet-10-bars-and-chrome-atlas.png) |
| **11** | 11 / ICON & GLYPH ATLAS SHEETS (800x480) | 2 | [`sheets/sheet-11-icons-glyphs-atlas.png`](./sheets/sheet-11-icons-glyphs-atlas.png) |

---

## Part 2 — Complete `179` Individual `800×480` Captures (`screens/`)

### 2.1 Core Performance, Buses Matrix & Mixer (`16` files — Sheet 01)
- [`screens/core-home-global.png`](./screens/core-home-global.png)
- [`screens/core-home-rack-focused.png`](./screens/core-home-rack-focused.png)
- [`screens/core-buses-tracks.png`](./screens/core-buses-tracks.png)
- [`screens/core-buses-racks.png`](./screens/core-buses-racks.png)
- [`screens/core-buses-global.png`](./screens/core-buses-global.png)
- [`screens/core-buses-outputs.png`](./screens/core-buses-outputs.png)
- [`screens/core-device-fx-trk.png`](./screens/core-device-fx-trk.png)
- [`screens/core-device-fx-rck.png`](./screens/core-device-fx-rck.png)
- [`screens/core-device-fx-senda.png`](./screens/core-device-fx-senda.png)
- [`screens/core-device-fx-sendb.png`](./screens/core-device-fx-sendb.png)
- [`screens/core-device-fx-mst.png`](./screens/core-device-fx-mst.png)
- [`screens/core-arranger.png`](./screens/core-arranger.png)
- [`screens/core-xyfx.png`](./screens/core-xyfx.png)
- [`screens/core-mixer-racks.png`](./screens/core-mixer-racks.png)
- [`screens/core-mixer-tracks.png`](./screens/core-mixer-tracks.png)
- [`screens/mixer-afs.png`](./screens/mixer-afs.png)

### 2.2 Track Menu Variants (`7` files — Sheet 02)
- [`screens/track-menu-sample.png`](./screens/track-menu-sample.png)
- [`screens/track-menu-shift.png`](./screens/track-menu-shift.png)
- [`screens/track-menu-bypass.png`](./screens/track-menu-bypass.png)
- [`screens/track-menu-midi.png`](./screens/track-menu-midi.png)
- [`screens/track-menu-thru.png`](./screens/track-menu-thru.png)
- [`screens/track-menu-as1.png`](./screens/track-menu-as1.png)
- [`screens/track-menu-plugin.png`](./screens/track-menu-plugin.png)

### 2.3 Track Modules & Sampling (`15` files — Sheet 03)
- [`screens/mod-playback.png`](./screens/mod-playback.png)
- [`screens/mod-set-scale.png`](./screens/mod-set-scale.png)
- [`screens/mod-set-slice.png`](./screens/mod-set-slice.png)
- [`screens/mod-browse.png`](./screens/mod-browse.png)
- [`screens/mod-amp-envelope.png`](./screens/mod-amp-envelope.png)
- [`screens/mod-lfo.png`](./screens/mod-lfo.png)
- [`screens/mod-sequence.png`](./screens/mod-sequence.png)
- [`screens/mod-motion.png`](./screens/mod-motion.png)
- [`screens/mod-midi-note.png`](./screens/mod-midi-note.png)
- [`screens/mod-midi-cc1.png`](./screens/mod-midi-cc1.png)
- [`screens/mod-midi-cc2.png`](./screens/mod-midi-cc2.png)
- [`screens/mod-midi-set-scale.png`](./screens/mod-midi-set-scale.png)
- [`screens/mod-plugin.png`](./screens/mod-plugin.png)
- [`screens/sampling-edit.png`](./screens/sampling-edit.png)
- [`screens/sampling-live.png`](./screens/sampling-live.png)

### 2.4 Project, Render & Utility Hub (`14` files — Sheet 04)
- [`screens/proj-main.png`](./screens/proj-main.png)
- [`screens/proj-open.png`](./screens/proj-open.png)
- [`screens/proj-delete.png`](./screens/proj-delete.png)
- [`screens/proj-import-rack.png`](./screens/proj-import-rack.png)
- [`screens/proj-render-audio.png`](./screens/proj-render-audio.png)
- [`screens/util-hub.png`](./screens/util-hub.png)
- [`screens/util-playback.png`](./screens/util-playback.png)
- [`screens/util-sync.png`](./screens/util-sync.png)
- [`screens/util-midi.png`](./screens/util-midi.png)
- [`screens/util-pads.png`](./screens/util-pads.png)
- [`screens/util-audio.png`](./screens/util-audio.png)
- [`screens/util-display.png`](./screens/util-display.png)
- [`screens/util-system.png`](./screens/util-system.png)
- [`screens/util-info.png`](./screens/util-info.png)

### 2.5 Utility Sub-Pages (`9` files — Sheet 05)
- [`screens/util-chmap-in.png`](./screens/util-chmap-in.png)
- [`screens/util-chmap-out.png`](./screens/util-chmap-out.png)
- [`screens/util-midi-ports.png`](./screens/util-midi-ports.png)
- [`screens/util-controllers.png`](./screens/util-controllers.png)
- [`screens/util-strip-user1.png`](./screens/util-strip-user1.png)
- [`screens/util-strip-user2.png`](./screens/util-strip-user2.png)
- [`screens/util-touch-cal.png`](./screens/util-touch-cal.png)
- [`screens/util-library.png`](./screens/util-library.png)
- [`screens/util-keyboard-map.png`](./screens/util-keyboard-map.png)

### 2.6 Popups Part 1 (`23` files — Sheet 06)
- [`screens/pop-bpm-quantize.png`](./screens/pop-bpm-quantize.png)
- [`screens/pop-track-type.png`](./screens/pop-track-type.png)
- [`screens/pop-copy-to-track.png`](./screens/pop-copy-to-track.png)
- [`screens/pop-copy-to-rack.png`](./screens/pop-copy-to-rack.png)
- [`screens/pop-confirm-delete-track.png`](./screens/pop-confirm-delete-track.png)
- [`screens/pop-copy-rack-to-rack.png`](./screens/pop-copy-rack-to-rack.png)
- [`screens/pop-confirm-delete-rack.png`](./screens/pop-confirm-delete-rack.png)
- [`screens/pop-midi-channel.png`](./screens/pop-midi-channel.png)
- [`screens/pop-midi-bank-select.png`](./screens/pop-midi-bank-select.png)
- [`screens/pop-midi-prog-change.png`](./screens/pop-midi-prog-change.png)
- [`screens/pop-midi-scale-type.png`](./screens/pop-midi-scale-type.png)
- [`screens/pop-as1-bank-select.png`](./screens/pop-as1-bank-select.png)
- [`screens/pop-as1-prog-change.png`](./screens/pop-as1-prog-change.png)
- [`screens/pop-plugin-select.png`](./screens/pop-plugin-select.png)
- [`screens/pop-plugin-presets.png`](./screens/pop-plugin-presets.png)
- [`screens/pop-fx1-ducker-type1.png`](./screens/pop-fx1-ducker-type1.png)
- [`screens/pop-fx-plugin-select.png`](./screens/pop-fx-plugin-select.png)
- [`screens/pop-fx-select.png`](./screens/pop-fx-select.png)
- [`screens/pop-fx2-ducker-type1.png`](./screens/pop-fx2-ducker-type1.png)
- [`screens/pop-track-source.png`](./screens/pop-track-source.png)
- [`screens/pop-playback-sample-edit.png`](./screens/pop-playback-sample-edit.png)
- [`screens/pop-scale-type.png`](./screens/pop-scale-type.png)
- [`screens/pop-slice-grid.png`](./screens/pop-slice-grid.png)

### 2.7 Popups Part 2 + 22 Ducker Sidechain Slot Popups (`43` files -> `66/66` Popups Total)
- [`screens/pop-lfo-shape.png`](./screens/pop-lfo-shape.png)
- [`screens/pop-lfo-setting.png`](./screens/pop-lfo-setting.png)
- [`screens/pop-lfo-destination.png`](./screens/pop-lfo-destination.png)
- [`screens/pop-env-setting.png`](./screens/pop-env-setting.png)
- [`screens/pop-motion-add-parameter.png`](./screens/pop-motion-add-parameter.png)
- [`screens/pop-browse-filter-type.png`](./screens/pop-browse-filter-type.png)
- [`screens/pop-browse-setting.png`](./screens/pop-browse-setting.png)
- [`screens/pop-sampling-source.png`](./screens/pop-sampling-source.png)
- [`screens/pop-sampling-discard.png`](./screens/pop-sampling-discard.png)
- [`screens/pop-sampling-edit-list.png`](./screens/pop-sampling-edit-list.png)
- [`screens/pop-sampling-save-selection.png`](./screens/pop-sampling-save-selection.png)
- [`screens/pop-touchstrip-pitch-range.png`](./screens/pop-touchstrip-pitch-range.png)
- [`screens/pop-touchstrip-select.png`](./screens/pop-touchstrip-select.png)
- [`screens/pop-touchstrip-delete.png`](./screens/pop-touchstrip-delete.png)
- [`screens/pop-channelmap-reset-in.png`](./screens/pop-channelmap-reset-in.png)
- [`screens/pop-channelmap-reset-out.png`](./screens/pop-channelmap-reset-out.png)
- [`screens/pop-library-add.png`](./screens/pop-library-add.png)
- [`screens/pop-library-remove.png`](./screens/pop-library-remove.png)
- [`screens/pop-controllers-profile.png`](./screens/pop-controllers-profile.png)
- [`screens/pop-controllers-learn-control.png`](./screens/pop-controllers-learn-control.png)
- [`screens/pop-confirm-mass-storage.png`](./screens/pop-confirm-mass-storage.png)
- [`screens/pop-master-ducker-type1.png`](./screens/pop-master-ducker-type1.png)
- [`screens/pop-mst1-ducker-type1.png`](./screens/pop-mst1-ducker-type1.png)
- [`screens/pop-mst2-ducker-type1.png`](./screens/pop-mst2-ducker-type1.png)
- [`screens/pop-mst3-ducker-type1.png`](./screens/pop-mst3-ducker-type1.png)
- [`screens/pop-mst4-ducker-type1.png`](./screens/pop-mst4-ducker-type1.png)
- [`screens/pop-mst5-ducker-type1.png`](./screens/pop-mst5-ducker-type1.png)
- [`screens/pop-rack0-ducker-type1.png`](./screens/pop-rack0-ducker-type1.png)
- [`screens/pop-rack1-ducker-type1.png`](./screens/pop-rack1-ducker-type1.png)
- [`screens/pop-rack2-ducker-type1.png`](./screens/pop-rack2-ducker-type1.png)
- [`screens/pop-rack3-ducker-type1.png`](./screens/pop-rack3-ducker-type1.png)
- [`screens/pop-send-ducker-type1.png`](./screens/pop-send-ducker-type1.png)
- [`screens/pop-senda1-ducker-type1.png`](./screens/pop-senda1-ducker-type1.png)
- [`screens/pop-senda2-ducker-type1.png`](./screens/pop-senda2-ducker-type1.png)
- [`screens/pop-senda3-ducker-type1.png`](./screens/pop-senda3-ducker-type1.png)
- [`screens/pop-sendb0-ducker-type1.png`](./screens/pop-sendb0-ducker-type1.png)
- [`screens/pop-sendb1-ducker-type1.png`](./screens/pop-sendb1-ducker-type1.png)
- [`screens/pop-sendb2-ducker-type1.png`](./screens/pop-sendb2-ducker-type1.png)
- [`screens/pop-sendb3-ducker-type1.png`](./screens/pop-sendb3-ducker-type1.png)
- [`screens/pop-trk2-ducker-type1.png`](./screens/pop-trk2-ducker-type1.png)
- [`screens/pop-trk3-ducker-type1.png`](./screens/pop-trk3-ducker-type1.png)
- [`screens/pop-trk4-ducker-type1.png`](./screens/pop-trk4-ducker-type1.png)
- [`screens/pop-trk5-ducker-type1.png`](./screens/pop-trk5-ducker-type1.png)

### 2.8 Runtime Modals, Dialogs, Keyboard, Progress, Toasts & PresetBrowser (`16` files — Sheet 08)
- [`screens/rt-dialog-keyboard.png`](./screens/rt-dialog-keyboard.png)
- [`screens/rt-dialog-error.png`](./screens/rt-dialog-error.png)
- [`screens/rt-message-info.png`](./screens/rt-message-info.png)
- [`screens/rt-message-caution.png`](./screens/rt-message-caution.png)
- [`screens/rt-message-error.png`](./screens/rt-message-error.png)
- [`screens/rt-progress-0.png`](./screens/rt-progress-0.png)
- [`screens/rt-progress-065.png`](./screens/rt-progress-065.png)
- [`screens/rt-progress-1.png`](./screens/rt-progress-1.png)
- [`screens/rt-toast-plain.png`](./screens/rt-toast-plain.png)
- [`screens/rt-toast-check.png`](./screens/rt-toast-check.png)
- [`screens/rt-toast-info.png`](./screens/rt-toast-info.png)
- [`screens/rt-toast-caution.png`](./screens/rt-toast-caution.png)
- [`screens/rt-toast-error.png`](./screens/rt-toast-error.png)
- [`screens/rt-toast-progress.png`](./screens/rt-toast-progress.png)
- [`screens/rt-toast-long.png`](./screens/rt-toast-long.png)
- [`screens/rt-preset-browser.png`](./screens/rt-preset-browser.png)

### 2.9 All `24` EffectPanel FX Visuals (`24` files — Sheet 09)
- [`screens/fx-autoFilter.png`](./screens/fx-autoFilter.png)
- [`screens/fx-chorus.png`](./screens/fx-chorus.png)
- [`screens/fx-compressor.png`](./screens/fx-compressor.png)
- [`screens/fx-distortion.png`](./screens/fx-distortion.png)
- [`screens/fx-ducker.png`](./screens/fx-ducker.png)
- [`screens/fx-flanger.png`](./screens/fx-flanger.png)
- [`screens/fx-gainTest.png`](./screens/fx-gainTest.png)
- [`screens/fx-delay.png`](./screens/fx-delay.png)
- [`screens/fx-lofi.png`](./screens/fx-lofi.png)
- [`screens/fx-masterLimiter.png`](./screens/fx-masterLimiter.png)
- [`screens/fx-multiDelay.png`](./screens/fx-multiDelay.png)
- [`screens/fx-filter.png`](./screens/fx-filter.png)
- [`screens/fx-multiReverb.png`](./screens/fx-multiReverb.png)
- [`screens/fx-none.png`](./screens/fx-none.png)
- [`screens/fx-eq2.png`](./screens/fx-eq2.png)
- [`screens/fx-phaser.png`](./screens/fx-phaser.png)
- [`screens/fx-plugin.png`](./screens/fx-plugin.png)
- [`screens/fx-reverb.png`](./screens/fx-reverb.png)
- [`screens/fx-saturator.png`](./screens/fx-saturator.png)
- [`screens/fx-delayBus.png`](./screens/fx-delayBus.png)
- [`screens/fx-studioComp.png`](./screens/fx-studioComp.png)
- [`screens/fx-studioEq.png`](./screens/fx-studioEq.png)
- [`screens/fx-utility.png`](./screens/fx-utility.png)
- [`screens/fx-vpitch.png`](./screens/fx-vpitch.png)

### 2.10 Bars, Chrome, Status & P-Lock States (`10` files — Sheet 10)
- [`screens/bar-status-dsp-norm-toast.png`](./screens/bar-status-dsp-norm-toast.png)
- [`screens/bar-status-dsp-warn-caution.png`](./screens/bar-status-dsp-warn-caution.png)
- [`screens/bar-status-mute-badge.png`](./screens/bar-status-mute-badge.png)
- [`screens/bar-status-solo-badge.png`](./screens/bar-status-solo-badge.png)
- [`screens/bar-status-deep-ellipsis.png`](./screens/bar-status-deep-ellipsis.png)
- [`screens/bar-context-back-menu.png`](./screens/bar-context-back-menu.png)
- [`screens/bar-context-track.png`](./screens/bar-context-track.png)
- [`screens/bar-context-type-bypass.png`](./screens/bar-context-type-bypass.png)
- [`screens/bar-context-preset-card.png`](./screens/bar-context-preset-card.png)
- [`screens/bar-strip-plock-step.png`](./screens/bar-strip-plock-step.png)

### 2.11 Icon & Glyph Atlases (`2` files — Sheet 11)
- [`screens/icon-effects-sheet.png`](./screens/icon-effects-sheet.png)
- [`screens/icon-glyphs-sheet.png`](./screens/icon-glyphs-sheet.png)

---

## Part 3 — Alternate Media (`5` files — `media/`) & CLAP Plugin Template (`1` file — `plugins/`)

### 3.1 Alternate Full-Screen Captures (`media/` — `5` files)
- [`media/deviceview.png`](./media/deviceview.png)
- [`media/mixer-racks.png`](./media/mixer-racks.png)
- [`media/mixer-tracks.png`](./media/mixer-tracks.png)
- [`media/sampler-editor.png`](./media/sampler-editor.png)
- [`media/sceneview.png`](./media/sceneview.png)

### 3.2 External CLAP Synth Plugin UI Template (`plugins/` — `1` file)
- [`plugins/template-synth-page.png`](./plugins/template-synth-page.png) — `sp16plugins` hardware-sized `800×480` CLAP synth remote-controls & `K1–K6` footer alignment template

**Inventory Verified:** `11` sheets + `179` screens + `5` media + `1` plugin = **`196` clean-room PNGs** (+ `catalog.json` + `audit-manifest.json`).

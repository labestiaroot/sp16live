---
trigger: always_on
---

# TORAIZ SP-16 Community Ecosystem Naming & Mainline 6.12 Target (Permanent Rule)

NEVER use or reference the deprecated legacy project name (`freesp` / `freesp16` / `FreeSP16`) in any code, documentation, roadmap, comment, test fixture, prompt, or commit message. That project no longer exists.

The canonical three community applications in the Pioneer DJ TORAIZ SP-16 ecosystem are:

1. **SP16:LIVE** (`labestiaroot/sp16live` — v3 Rust `16×16` OS on Linux `6.12 LTS`, and `labestiaroot/livesp16` — v2 C++20 `0% JUCE`)
2. **DriftOS** (`hdslave/DriftOS`, plus `hdslave/sp16plugins` & `hdslave/DriftNet`) — hdslave's open-source sampler and groovebox (C++, modular `src/hal/` + `src/platform/`).
3. **Ember16 / sp16-app** (`Tristantinus/sp16-app`) — Tristantinus's pure-C SP-16 application (`src/audio.c`, `src/panel.c`, `src/touchcal.c`, `src/gpufb.c`, `src/gles.c`, `src/midi_in.c`, `src/midi_out.c`, `src/threads.c`).

All shared Mainline Linux `6.12 LTS` ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel)) drivers, `sp16-hal` `6.12`-only userspace layers, and Tristan's `sp16boot` **`BOOT-CONTRACT v0.2`** (`app.ini` with `kernel=6.12`, `exe=launch.sh`, `data=sp16live`) target **Mainline Linux `6.12 LTS` ONLY** inside `labestiaroot/sp16live` (zero dual-kernel `3.0.101` compatibility layers; stock-kernel apps boot directly from `sp16boot` under stock `3.0.101`).

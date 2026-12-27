# Third-Party Dependencies & Ecosystem Acknowledgments

## Rust Workspace Crates

All Rust dependencies are audited via `cargo deny` (`deny.toml`) and `cargo audit` in CI. Only permissive open-source licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`) are permitted in the dependency graph.

Core runtime/tooling dependencies include:
- **CBOR / Serialization:** `ciborium` / `serde` (Apache-2.0 / MIT)
- **Typography & Rendering:** `fontdue` / `ab_glyph` & Inter 4.1 font metrics (OFL-1.1 / MIT / Apache-2.0)
- **Audio & Codec Testing:** Pure-Rust clean-room WAV/AIFF/FLAC decoders in `sp16-model` (zero external proprietary codecs)
- **CLAP 1.2 ABI:** Clean-room `#[repr(C)]` ABI definitions compatible with the open-source MIT-licensed [CLAP (Clever Audio Plugin)](https://github.com/free-audio/clap) specification.

## Community Ecosystem & Linux `6.12 LTS` Stack

SP16:LIVE runs on the open-source Pioneer DJ TORAIZ SP-16 Mainline Linux `6.12 LTS` ecosystem:
- **Mainline Linux `6.12 LTS` Kernel (`labestiaroot/newkernel`):** GPL-2.0-only Linux kernel + i.MX6Q Device Tree + `sp16-wdog` / `sp16-audio-irqs` / `sp16-app-init.sh`.
- **Bootmenu (`sp16boot`, `BOOT-CONTRACT v0.2`):** Zero-Flash USB bootloader selecting between stock firmware and Mainline `6.12 LTS` community applications.
- **GNU/Linux `armhf` Runtime Libraries (bundled in release archives):** Debian Bookworm `armhf` (`glibc`, `libgcc_s`, `libstdc++`, `alsa-lib`, `etnaviv` Mesa DRI), distributed under their respective upstream LGPL/GPL/MIT licenses.

## Trademark Notice

All third-party trademarks (**Pioneer DJ**, **AlphaTheta**, **TORAIZ SP-16**, **PRO DJ LINK**, **Sequential**, **Prophet-6**) belong to their respective owners. See [`LICENSING.md`](./LICENSING.md).

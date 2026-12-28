# Third-Party Dependencies & Ecosystem Acknowledgments

## Rust Workspace Crates

All Rust dependencies are audited via `cargo deny` (`deny.toml`) and `cargo audit` in CI. The workspace crates have **zero runtime external crate dependencies** — they are 100% clean-room Rust using only `core`/`std` and each other. The only external crates in `Cargo.lock` are build-time dependencies for compiling the bundled C11 libraries (`cc`, `find-msvc-tools`, and `shlex`).

License allowlist (`deny.toml`): `AGPL-3.0-only`, `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `Unicode-DFS-2016`, `BSL-1.0`, `CC0-1.0`, and `MPL-2.0`.

Clean-room implementation highlights:
- **CBOR / Serialization:** Native clean-room CBOR v2 encoder/decoder in `sp16-model` (zero `ciborium`/`serde` runtime crates).
- **Typography & Rendering:** Clean-room 8-bit AA `GlyphAtlas` with bundled Inter 4.1 metrics (OFL-1.1) in `sp16-render` (zero `fontdue`/`ab_glyph` runtime crates).
- **Audio & Codec Testing:** Pure-Rust clean-room WAV/AIFF/FLAC decoders in `sp16-model`/`sp16-audio` (zero external proprietary codecs).
- **CLAP 1.2 ABI:** Clean-room `#[repr(C)]` ABI definitions compatible with the open-source MIT-licensed [CLAP (Clever Audio Plugin)](https://github.com/free-audio/clap) specification.

## Community Ecosystem & Linux `6.12 LTS` Stack

SP16:LIVE runs on the open-source Pioneer DJ TORAIZ SP-16 Mainline Linux `6.12 LTS` ecosystem:
- **Mainline Linux `6.12 LTS` Kernel (`labestiaroot/newkernel`):** GPL-2.0-only Linux kernel + i.MX6Q Device Tree + `sp16-wdog` / `sp16-audio-irqs` / `sp16-app-init.sh`.
- **Bootmenu (`sp16boot`, `BOOT-CONTRACT v0.2`):** Zero-Flash USB bootloader selecting between stock firmware and Mainline `6.12 LTS` community applications.
- **GNU/Linux `armhf` Runtime Libraries (bundled in release archives):** Debian Bookworm `armhf` (`glibc`, `libgcc_s`, `libstdc++`, `alsa-lib`, `etnaviv` Mesa DRI), distributed under their respective upstream LGPL/GPL/MIT licenses.

## Trademark Notice

All third-party trademarks (**Pioneer DJ**, **AlphaTheta**, **TORAIZ SP-16**, **PRO DJ LINK**, **Sequential**, **Prophet-6**) belong to their respective owners. See [`LICENSING.md`](./LICENSING.md).

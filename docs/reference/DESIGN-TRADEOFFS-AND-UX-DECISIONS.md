# Design Trade-Offs, Systems Architecture & Pro Groovebox UX Decisions (`SP16:LIVE v3`)

> **Document ID:** `DESIGN-TRADEOFFS-AND-UX-DECISIONS` · **Status:** `FROZEN REFERENCE (Wave 0 SSOT Synthesis)` · **Date:** `2026-12-26`
> **Repository & License:** **`labestiaroot/sp16live`** (`AGPL-3.0-only`, clean-slate **Rust** + C11 `sp16-hal` / `sp16-neon` on **Mainline Linux `6.12 LTS`**)
> **Authoritative SSOT Specs:** [`PRD-SP16LIVE-V3-RUST.md`](../00-inception/PRD-SP16LIVE-V3-RUST.md) · [`ADR-V3-ARCHITECTURE-AND-CRATES.md`](../00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md) · [`THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](../00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) · [`SP16-HARDWARE-TRUTH-612.md`](../00-inception/SP16-HARDWARE-TRUTH-612.md) · [`LEGACY-BUGHUNT-LESSONS.md`](../00-inception/LEGACY-BUGHUNT-LESSONS.md)
> **Reference Companions:** [`linux-612-ecosystem.md`](./linux-612-ecosystem.md) · [`screen-and-workflow-catalog.md`](./screens-and-workflows/screen-and-workflow-catalog.md) · [`hal-contract.json`](./hal-contract/hal-contract.json)
> **Clean-Room & Safety Policy:** `INV-FW-03` (zero `dm-crypt` key filenames/bytes, zero RFC 1918 LAN IPs — `${SP16_IP}` or `169.254.16.16/16` only, zero host absolute paths — `${WORKSPACE_ROOT}` / `${CARGO_TARGET_DIR}` only, zero deprecated project names).

---

## 0. Purpose & Architectural Synthesis Scope

This reference codifies **every architectural, systems-language, kernel/ABI, physical-control, UI/UX, and live-stage reliability trade-off** behind **`SP16:LIVE v3`**. It reconciles:
1. Forensic lessons from the legacy C++20 `livesp16` (`two-layer`) codebase (`1,139` source files / `227,875` LOC + `618` test files / `237,936` LOC across `19` modules), where a full-codebase audit uncovered **`66` P0, `112` P1, and `~57` P2** defects clustered around **`10` systemic design flaws**, **`30+` shadow state copies**, and six active UI/routing regressions (`R-1..R-6`) concentrated inside the upper `37.2%` (`84,786` LOC) orchestration/UI slice.
2. Live-hardware silicon findings across stock `3.0.101` (`armel softfp <= GLIBC_2.13`, Vivante `SZ_16M = 16 MiB`, Triple-SSI audio, `M2 uCOM` `3 ms` SPI, `DSX1128` resistive touch) and **Mainline Linux `6.12 LTS`** (`labestiaroot/newkernel`, `6.12.120-sp16`, `BOOT-CONTRACT v0.2`, `armv7-unknown-linux-gnueabihf` `armhf`, Mesa `etnaviv` DRM/GBM/EGL, `spidev`, `GPIO_V2`).
3. **SSOT Precedence Rule:** Where transitional C++20 design docs used `1280×768 lpx` (`0.625×` downscaled) UI measurements, **`SP16:LIVE v3` binds strictly to native `1:1` `800×480 px` integer pixels (`52 + 364 + 64 px`, touch targets `>= 44×40 px`)** as frozen in [`PRD-SP16LIVE-V3-RUST.md`](../00-inception/PRD-SP16LIVE-V3-RUST.md).

---

## 1. Systems Language, Kernel & ABI Trade-Offs

### 1.1 Why Clean-Slate Rust on Linux `6.12 LTS` + C11 `sp16-neon` / `sp16-hal`

On the Pioneer DJ TORAIZ SP-16 (`MCIMX6Q5EYM10AD` i.MX6Quad, `4× Cortex-A9 @ 996 MHz`, `VFPv3-D32 + NEONv1`, `1 GiB` DDR3, `0` swap, **no hardware `udiv`/`sdiv`**), systems language feasibility is dictated by the target kernel's dynamic linker, libc floor, GPU driver stack, and `libstd` constraints.

| Criterion | **Rust Clean-Slate on `6.12 LTS` (CHOSEN v3)** | **C++20 Clean-Slate Upper SSOT** | **Pure C11 / C23** | **Hybrid Split-ABI / Dual-Lang** | **Rust on Stock `3.0.101` (HARD NO-GO)** |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Target Kernel & Triple** | Mainline `6.12 LTS` (`newkernel` `BOOT-CONTRACT v0.2`), `armv7-unknown-linux-gnueabihf` (`armhf` Tier 2 w/ Host Tools) | `3.0.101` (`armel softfp <= GLIBC_2.13`) or `6.12 LTS` (`armhf`) | `3.0.101` (`armel`) or `6.12 LTS` (`armhf`) | Mixed `armel`/`armhf` or Rust `no_std` + C++20/C11 | `3.0.101` (`armel softfp <= GLIBC_2.13`) — **BLOCKED** |
| **Libc / Dynamic Linker** | Bookworm `armhf` **`glibc 2.36`** bundled in `apps/sp16live/lib/` (`/lib/ld-linux-armhf.so.3`); native `time64`, `getrandom`, `statx` | Wheezy `eglibc 2.13` (`3.0.101`) or Bookworm `glibc 2.36` (`6.12`); `-static-libstdc++` | Minimal `glibc` or static `musl` (w/ `time32` shim on `3.0.101`) | Dual sysroots or `repr(C)` seam (`shm` / FFI) | Rust `std >= 1.64` requires **`>= GLIBC_2.17` + `Linux >= 3.2`** (`getauxval@2.16`, `clock_gettime@2.17`, `secure_getenv@2.17`); static `musl` breaks `dlopen` |
| **GPU & `.clap` `dlopen()`** | **100% Native:** `dlopen()` loads Mesa `etnaviv_dri.so` (`26.2.8` DRM/GBM/EGL) and `armhf` `.clap` plugins (`clack-host`) | Native `dlopen()` on Vivante `-fb` (`3.0.101`, `495/495` ELFs `0x05000002`) or `etnaviv` (`6.12`) | Native `dlopen()` on `glibc`; blocked on static `musl` | Cross-ABI `shm` copy (`+5–30 µs` jitter) if split-process | **DOUBLE-BLOCKED:** static `musl` stubs `dlopen() -> NULL`; dynamic `musl` cannot load `glibc` Vivante `-fb` or `.clap` `.so`s |
| **Memory & Concurrency Safety** | **Compile-Time Enforced:** `#![no_std]` RT crates (`sp16-core`, `sp16-dsp`, `sp16-seq`), `#![forbid(unsafe_code)]` on 6 crates, `Send`/`Sync` eliminates 4-core UAFs & data races | Discipline-based: relies on `rt-lint.py`, ASan/TSan, `APP_RT_CHECKS`; UAFs (`UtilityPopups`, `SpscQueue` races) possible without vigilance | Manual pointers & lifetimes; high UAF/leak risk across `10+` screens, `42` popups, `UndoLog`, and CLAP | Safety only on one side of FFI seam; breaks unified ASan/TSan/L4 | Crippled by `#![no_std]` workarounds or `1.63.0` (2022) toolchain freeze; unsafe `-Z build-std` hacks |
| **UI / State SSOT Expressiveness** | **Best-in-Class:** Algebraic `enum`/`match` + exhaustive visitors + Elm/TEA `view(&AppSnapshot)` = `0` shadow copies by construction | Strong with `std::variant` + `std::visit` + `-Werror=switch`, but requires rebuilding upper `37.2%` discipline | Weak (`void*` callbacks, manual tagged unions, zero exhaustive match) | Duplicated model projections across C++/Rust FFI boundary | Hampered by `no_std` or broken GPU stack |
| **ARMv7 NEON & VFPv3-D32** | **Clean & Bit-Exact:** `native/sp16-neon` C11 (`-mfpu=neon -ffp-contract=off -fno-fast-math`) + stable `asm!("vmrs/vmsr fpscr")` (`0x0300_0000`) | Native `arm_neon.h` (`F32x4.h`); requires explicit `0x7F80_0000` NaN mask on ARMv7 | Native `arm_neon.h`; easy to miss `FPSCR` guards per module | Extra FFI layer over DSP | Nightly-only `core::arch::arm` (`#111800`) + subnormal trap (`#129880`) |
| **DSP Hard-Float Throughput** | **`~20%` faster DSP** (`armhf` measured `365.1 µs` vs `softfp` `448.0 µs` / 64-frame block) | `softfp` on `3.0.101`; `armhf` on `6.12` | `armhf` on `6.12` | ABI penalty across boundary | `softfp` only on `3.0.101` |
| **HAL & CLAP ABI Friction** | Thin audited FFI: `sp16-hal-sys` (`libsp16_hal.a` `6.12`) + `clack-host` (`sp16-audio/src/clap_host.rs` sole `unsafe` audio file) | Zero FFI friction (`#include <clap/clap.h>`, `sp16::hal` C++20 RAII) | Zero FFI friction | Highest friction (`cbindgen` + `bindgen` + dual build/CI) | Blocked for `.clap` under `musl` / `glibc 2.13` |
| **Verdict** | **TARGET PRODUCTION OS (`SP16:LIVE v3`)** | Best only for short-term `3.0.101` maintenance | Ideal for `sp16-hal` / `sp16-neon` / `Ember16`, not `16×16` DAW | Rejected (dual-toolchain tax, worst of both worlds) | **PERMANENTLY REJECTED** |

### 1.2 Why `3.0.101` + `musl` Are Hard No-Gos and Why Dynamic Bookworm `armhf` Wins

1. **The `3.0.101` (`eglibc 2.13`) Binary Wall:**
   - Inspection of the stock firmware `lib.sfs` (`495/495` ELFs) proved `100%` of system libraries (`libGAL-fb.so`, `libEGL-fb.so`, `libGLESv2-fb.so.2.0.0`, `libc-2.13.so`) use `e_flags = 0x5000002` (`armel softfp`, `/lib/ld-linux.so.3`, `<= GLIBC_2.13`). Mixing `armhf` (`Tag_ABI_VFP_args: VFP registers`) with `softfp` corrupts register passing (`s0..s15` vs `r0..r3`) and fails dynamic linking.
   - Simultaneously, Rust `std` (`>= 1.64`) emits hard symbol dependencies on `GLIBC_2.16+`/`2.17+` (`getauxval`, `clock_gettime`, `secure_getenv`, `__cxa_thread_atexit_impl`) and assumes `Linux >= 3.2`. Freezing on Rust `1.63.0` breaks modern `clack-host`/`clap-sys` crates; `-Z build-std` against `2.13` is unsupported.
2. **Why Static `musl` Fails Even on `6.12 LTS` (`apps/sp16live/` Dynamic Bundle Wins):**
   - Static `musl` (`armv7-unknown-linux-musleabihf`) is ideal for `sp16boot`/initramfs recovery daemons, but **fatal** for a stage groovebox hosting GPU acceleration and external `.clap` plugins:
     - Static `musl` provides a no-op `dlopen()` stub returning `NULL`, blocking both **Mesa `etnaviv_dri.so` (`26.2.8`)** (killing 60 FPS GPU rendering) and **third-party `armhf` `.clap` plugins** (`Plugins/`).
     - Even dynamic `musl` collides with `glibc`-linked `.clap` DSOs over TLS layout, dynamic linker symbols, and allocator state.
     - Historically on SP-16, `musl` triggered **`MUSL-TRAP-01..04`**: `sched_setscheduler()` returning `-ENOSYS` (`errno 38`), `128 KiB` default thread stacks causing `SIGSEGV rc=139` on 256 KiB TDM buffers, and `time64` (`sizeof(time_t) == 8`) silently breaking `32`-bit ALSA kernel ioctl structs (`SNDRV_PCM_IOCTL_SYNC_PTR`).
   - **Binding `apps/sp16live/` Solution:** Because `newkernel` `initramfs` (`<= 8 MiB`) has no `/lib/libc.so.6`, Mesa, or `/usr/share/alsa/alsa.conf`, `packaging/sp16live-bundle/` bundles a closed, `<= 16 MiB` Debian Bookworm `armhf` (`glibc 2.36`) `DT_NEEDED` closure (`ld-linux-armhf.so.3`, `libc.so.6`, `libasound.so.2`, `libdrm.so.2`, `libgbm.so.1`, `libEGL.so.1`, `libGLESv2.so.2`, `lib/dri/etnaviv_dri.so`, `share/alsa/alsa.conf`) launched directly via `exec "$BOOTMENU_APP_DIR/lib/ld-linux-armhf.so.3" --library-path "$BOOTMENU_APP_DIR/lib" "$BOOTMENU_APP_DIR/sp16live" "$@"`.

### 1.3 Why `native/sp16-neon` C11 Bridges Nightly Rust NEON (`#111800`) + ARMv7 NaN Trap

1. **Nightly-Only `core::arch::arm` (`#111800` / `#129880`):** Unlike AArch64, 32-bit ARMv7 NEON intrinsics in Rust remain unstable (`#![feature(stdarch_arm_neon_intrinsics)]`) due to subnormal-flushing semantics soundness issue `#129880`. Relying on LLVM auto-vectorization in pure Rust is brittle under strict `-ffp-contract=off` audio invariants.
2. **ARMv7 Missing `vmaxnm` / `vminnm`:** ARMv7-A NEON lacks IEEE-754 number-preferring `vmaxnm.f32`/`vminnm.f32` (ARMv8 only). Hardware `vmaxq_f32`/`vminq_f32` **propagate `NaN` regardless of operand order**, which passes desktop x86 SSE2 tests (`maxps` returns second operand) while permanently latching audio output to `NaN` on real SP-16 silicon!
3. **C11 `sp16-neon` Boundary (`native/sp16-neon/src/`, `~400` LOC):**
   - Compiled on `armv7-unknown-linux-gnueabihf` with `-std=c11 -O3 -mfpu=neon -ffp-contract=off -fno-fast-math -march=armv7-a -mfloat-abi=hard -Wall -Wextra -Werror -pedantic` (and portable scalar C11 on `x86_64` host CI).
   - `sp16_neon_set_fpscr_fz_dn()` executes read-modify-write `vmrs`/`vmsr fpscr` setting bit `24` (`FZ`) + bit `25` (`DN`) (`0x0300_0000`, full snapshot `0x6300_0010`) without clobbering NZCV/rounding flags.
   - `sp16_neon_scrub_nonfinite_f32()` applies a branchless `uint32x4_t` bitmask (`(bits & 0x7F80_0000) == 0x7F80_0000` for `qNaN`/`sNaN`/`±Inf`, plus `(bits & 0x7F80_0000) == 0` subnormal flush preserving `+0.0f`) **before** any clamp, mix, or DAC packing.

### 1.4 Acyclic 10-Crate Rust Architecture & Strict `unsafe` Containment

`SP16:LIVE v3` partitions the workspace into `10` strictly layered crates (`Tier 4 -> Tier 3 -> Tier 2 -> Tier 1 -> Tier 0`, zero dependency cycles) + `2` C11 libraries (`native/sp16-hal-612` / `libsp16_hal.a`, `native/sp16-neon` / `libsp16_neon.a`):

- **`#![no_std]` Zero-Heap RT Crates (`4`):** `sp16-core` (`#![forbid(unsafe_code)]`), `sp16-hal-sys` (`unsafe` isolated to `src/ffi.rs`), `sp16-dsp` (`unsafe` isolated to `src/neon_ffi.rs`), `sp16-seq` (`#![forbid(unsafe_code)]`).
- **`#![forbid(unsafe_code)]` Pure Crates (`6`):** `sp16-core`, `sp16-seq`, `sp16-model`, `sp16-ui`, `sp16-app`, `sp16-sim`.
- **Trait-Injected Hardware Decoupling:** `sp16-audio` does **not** depend on `sp16-hal-sys`; it consumes `AudioIoSink`, `ClockSource`, and `RtThreadHooks` traits so `sp16-sim` links zero Linux `6.12` hardware code and runs `Wire-to-Glass` tests deterministically on `x86_64` CI.

---

## 2. Complete Physical Hardware Control & 1-Hand Ergonomics Matrix

### 2.1 Non-Negotiable Physical Silicon Realities

Every physical mapping in `sp16-core::surface` (`GestureRule`) is constrained by physical hardware switches measured on `QRT1001` and live `M2 uCOM` telemetry (`128 B` cyclic SPI @ `3 ms` on Core 2 `SCHED_FIFO 90`):

| Hardware Element | Verified Silicon Reality | Binding v3 Design Consequence |
| :--- | :--- | :--- |
| **`K1–K6` Rotary Encoders** | Incremental quadrature encoders (`RX[48..61]` `int16_t` wrap-around) with **NO physical push switch**. | Any "press K1..K6 to reset" design is physically impossible; replaced uniformly by **`SHIFT + Tap K-column (1..6)`** (`INV-V3-07`). |
| **`Selector` Encoder** | Sole rotary encoder equipped with a physical momentary push switch (`SelectorPush`). | Primary context-navigation wheel + push confirm; `SHIFT + SelectorPush` opens the **1-Hand Context Action Sheet** (`COPY/PASTE/DUP/SWAP/CLEAR/RENAME/REDO`). |
| **`DSX1128` Touchscreen** | **Single-touch 4-wire resistive** `800×480` read via `M2 uCOM` `RX[0x2C..0x2F]` (`4`-sample `12 ms` debounce, `jumpMax=48`, affine `\|det\| >= 1e-6`). No `/dev/input/ts0`, no multi-touch (`ERR-01`). | Touch targets **`>= 44×40 px` native**; zero pinch-zoom or two-finger gestures; drag lists use `8 px` threshold + `48 px` hardware scroll rails + `Selector` parity. |
| **`POWER` Key** | **`RX[5]` bit `4` active-LOW** (`>= 50 ms` / `>= 17` valid CRC frames debounce). `RX[62] & 1` is **NOT** Power (it echoes `TX[102]` `HardMute`). | Short tap (`< 1.5 s`) ignored on stage; hold `>= 1.5 s` opens **Power / Exit Sheet** (`[SAVE & POWER OFF]`, `[RETURN TO SP16BOOT]`, `[CANCEL]`). |
| **1-Hand Modifier Law (`INV-V3-03`)** | Performing in a dark club with one hand on a mixer requires zero two-hand gymnastics. | Compile-time `const` check enforces `rule.modifier_mask.count_ones() <= 1`. **Zero 3-finger chords** exist anywhere in the OS. |

### 2.2 Complete Button-by-Button Binding Table (Binding v3 Control Spec)

| Physical Control | `Tap` (`0` Modifiers) | `Hold + Pad / Step / Encoder` (`1` Modifier) | `SHIFT + Control` (`1` Modifier) |
| :--- | :--- | :--- | :--- |
| **`HOME`** | **ALWAYS Home/Perform** (`[PERF]`, `<= 1` frame, `0 ms` timer delay, `INV-V3-04`). | None (prohibited to preserve instant tap latency). | **Utility** screen (`[⚙]`). |
| **`SCENE`** | **Toggle Rack Layer** (`RACKS 1..16` <-> `TRACKS 1..16` on Pads & Home `4×4` Matrix). | **`HOLD SCENE + Pad R (1..16)`** = Instant jump `active_rack = R` from **ANY** screen without closing active sheet (`SampleBrowser` updates `SoundTarget.rack`, Mixer swaps `[Rxx · TRACKS]`). | **Mixer (`[RACKS 1-16]` view)**. |
| **`PATTERN`** | **Sequencer** screen (`[SEQ]`). | **`HOLD PATTERN + Step P (1..16)`** = Quantized Pattern Select `P01..P16` using visible **`SCOPE: ALL \| RACK \| TRK`** banner (tap `SCOPE` pill or turn `Selector` while held). | **Length / Polymeter Mode** (amber banner; `STEP 1..16` sets exact end-step `1..64`, `BAR 1..4` switches bar, `[DONE]`/`BACK` exits). |
| **`TRACK`** | **Silent Track Pad Mode toggle** (`TRACK` LED amber; Pads `1..16` select `T01..T16` silently with `0` note-on triggers; tap again -> Normal Play). | **`HOLD TRACK + Pad T (1..16)`** = Momentary Silent Select `active_track = T` (`0` triggers) from **ANY** screen; reverts on release. | **Track View** (`[TRK]`). |
| **`SHIFT`** | Held momentary modifier (`flags bit 0`; enables `Fine` encoders, `Tap K-col` reset, `BACK` Undo, `SelectorPush` Action Sheet). | Combinable with **at most 1** secondary control (`modifier_mask` `<= 1` bit). | N/A (is the modifier). |
| **`MUTE`** | **Mute Pad Mode toggle** (Pads mute/unmute Racks on Rack Layer or Tracks on Track Layer; stages into latch if Arm Mute Latch active). | **`HOLD MUTE + Pad N (1..16)`** = **Solo toggle** (Rack `N` on Rack Layer, Track `N` on Track Layer). | **Arm Mute Latch toggle** (buffers mute edits into `pending_mute_mask` and commits atomically on bar/beat boundary, `INV-V3-14`). |
| **`DELETE`** | Contextual delete/clear for focused selection (in `SampleBrowser`: reference-checked sample delete across all `256` Tracks; in `Arranger`: delete focused row). | **`HOLD DELETE + Step S`** = Clear trigger + P-Locks on Step `S` (1-hand step erase). | **`SHIFT + DELETE`** = Clear active Track triggers (or open confirm modal for destructive Rack/Project delete). |
| **`SAMPLING`** | **Sampling** screen (`[LIVE RECORD \| WAVE EDIT \| RESAMPLE]` targeting `SoundTarget`). | None. | Quick-open **Wave Edit** / Resample source selector for active Track. |
| **`PLAY`** | Start / Pause master `960` PPQ transport (all populated Racks phase-locked). | None. | **Re-sync / Restart** from Bar `1` Beat `1` without audio interruption. |
| **`STOP`** | 1st tap = Stop transport (FX/reverb tails ring naturally); 2nd tap `< 1.0 s` = silence ringing voices. | None. | **Panic** (immediate All-Notes-Off, `16`-sample voice fade, flush all FX/CLAP tails, MIDI CC `123` on all `16` channels). |
| **`REC`** | Toggle Live Pad/Step Record arm (`REC` LED solid red). | None. | Toggle **Motion Record** arm (`K1–K6` & Touch Strip write motion lanes). |
| **`SLICE`** | **Slice Pad Mode toggle** (Pads `1..16` trigger slices; `BAR 1..4` switches slice banks `1..64`). | None. | **ALWAYS opens `Set Slice` editor** for active Track regardless of current Pad Mode. |
| **`SCALE`** | **Scale Pad Mode toggle** (Pads `1..16` play active Track in scale; `BAR 1..4` shifts octave). | None. | **ALWAYS opens `Set Scale` editor** for active Track regardless of current Pad Mode. |
| **`TAP`** | Tap Tempo averaging (`>= 3` taps updates project BPM seamlessly without stopping clock). | None. | Open **Tempo / Quantize / Swing** sheet. |
| **`BAR 1..4`** | Select Bar page `1..4` (`1..16`, `17..32`, `33..48`, `49..64`), Slice bank `1..4`, Scale octave, or Mixer bank `1-8`/`9-16`. | None. | **`SHIFT + BAR 1..4`** = Set active pattern length directly to `1 / 2 / 3 / 4` bars (`16 / 32 / 48 / 64` steps). |
| **`16 Pads`** | Velocity-sensitive trigger / action per active Layer & Pad Mode (`PLAY_NORMAL`, `SILENT_TRACK`, `MUTE`, `SLICE`, `SCALE`, `RACK_LAYER`). Inside `SampleBrowser`: selects `SoundTarget.track` & auditions live **without closing browser**. | Target of `HOLD SCENE`, `HOLD TRACK`, or `HOLD MUTE`. | `SHIFT + Pad 1..16` = Quick-select Track/Rack Color swatch inside Rename/Color sheet; no-op elsewhere (prevents misfires). |
| **`16 Step Keys`** | Toggle step trigger `1..16` on active `(rack, track, pattern, shown_bar)`. In Length mode: set exact end-step `1..64`. | **`HOLD STEP S + Turn K1..K6`** = P-Lock edit on Step `S` (Footer bar displays `P-LOCK · STEP S`). | **`SHIFT + STEP S`** = Clear all P-Locks on Step `S` (preserves trigger; toast confirms). |
| **`Selector` Turn / Push** | **Turn:** Navigate/scroll/focus (Track View `[SRC]->[ADSR]->[LFO]->[FX1..3]`, browser, mixer strip, H-zoom).<br>**Push:** Confirm / Load / Enter focused item. | While `HOLD PATTERN`: cycles `SCOPE: ALL \| RACK \| TRK`. | **Turn:** Fast-page scroll (`×8`) / waveform V-zoom.<br>**Push:** Opens **1-Hand Context Action Sheet** (`COPY/PASTE/DUP/SWAP/CLEAR/RENAME/REDO`). |
| **`K1–K6` Turn** *(No Push)* | Adjust bound parameter `1..6` of active Footer page (touch-tap K-col `1..6` focuses/drags). | With `HOLD STEP S`: edits P-Lock value on Step `S`. | **`SHIFT + Turn K1..K6`:** Fine Tune (`10×`).<br>**`SHIFT + Tap K-col (1..6)`:** **Reset parameter to default**. |
| **`Touch Strip` (`AD7147`)** | **Ribbon:** Continuous modulation (`0..127`, `3 ms` poll).<br>**`MODE`:** Cycle `PITCH \| REPEAT \| USER 1 \| USER 2 \| XY FX`.<br>**`HOLD`:** Latch strip value. | None. | **Ribbon:** `0.25×` fine range.<br>**`MODE`:** Open Touch Strip Assignment Sheet.<br>**`HOLD`:** Reset latched strip to center. |
| **`Prophet-6` Controls** | **`ACTIVE`:** Toggle AFS bypass on current exclusive owner (opens `AFS Busy` modal if owned elsewhere).<br>**`DRIVE/HP/LP/RES`:** Real-time analog CV (`DAC7811 [4..3276]`, `50 ms` slew). | None. | **`ACTIVE`:** Open Prophet-6 AFS Routing & Owner Sheet.<br>**Knobs:** Fine numeric overlay in Footer owner bar. |
| **`USB STOP` / `POWER`** | **`USB STOP`:** Safe unmount non-session USB (`USB SAFE TO REMOVE`).<br>**`POWER` (< 1.5 s):** Ignored. | **`POWER >= 1.5 s`:** Opens **Power / Exit Sheet** (`[SAVE & POWER OFF]`, `[RETURN TO SP16BOOT]`, `[CANCEL]`). | **`SHIFT + USB STOP`:** Re-scan / remount USB-A volume. |

### 2.3 Eliminated Broken / Awkward v2 Combos (Compile-Time Enforced `<= 1` Modifier)

| Eliminated v2 Combo | Why It Failed in Dark Booths / Hardware | Binding 1-Hand v3 Replacement (`<= 1` Modifier) |
| :--- | :--- | :--- |
| **`HOLD SCENE + PAD N + PAD M`** (`2`-pad sequential chord) | Required holding `SCENE` across two pad presses (`sceneJumpScene_` + `sceneOpenedTrack_` race); broke if `SCENE` released early. | **`HOLD SCENE + Pad R`** jumps directly to Rack `R`; tap `[TRK]` or `Pad T` afterward (or **`HOLD TRACK + Pad T`**). |
| **`HOLD PATTERN + PAD S -> PAD T -> PAD P`** (`3`-pad teleport) | Impossible 1-handed stretch across `PATTERN` + 3 pads (`patternCascadeStage_` state machine); silent-mode race caused misfires. | **`HOLD PATTERN + Step P (1..16)`** with visible **`SCOPE: ALL \| RACK \| TRK`** bar (`Selector` turn or touch tap switches scope). |
| **`SHIFT + MUTE + PAD`** (`3`-key chord) | Required two hands (`SHIFT` + `MUTE` + `PAD`) to arm/solo on live stage. | **`SHIFT + MUTE`** toggles **Arm Mute Latch** (then 1-hand Pad taps stage mutes); **`HOLD MUTE + Pad N`** toggles **Solo**. |
| **`SHIFT + PATTERN + PAD`** (`3`-key chord) | Ambiguous destructive `Clear Triggers` hidden behind `3`-key hold, dangerously close to `PATTERN + PAD` cascade. | **`SHIFT + SelectorPush`** -> `[CLEAR]` (with Undo via `SHIFT + BACK`) or **`SHIFT + DELETE`** (`1` modifier). |
| **`SHIFT + HOME` hidden `600 ms` long-press** | Hidden timer split `HOME` vs `Utility` and delayed navigation response. | **`HOME` Tap** = ALWAYS immediate Home/Perform (`0 ms` timer); **`SHIFT + HOME`** = ALWAYS Utility (`INV-V3-04`). |
| **`K1–K6 Push` to reset parameter** | Physical SP-16 `K1–K6` encoders **have no push switch** (`QRT1001` hardware truth). | **`SHIFT + Tap K-column (1..6)`** on touchscreen (`>= 44×44 px` footer column) deterministically resets bound parameter (`INV-V3-07`). |

---

## 3. SSOT Focus, Pad Routing, FX Picker & UI Chrome Trade-Offs

### 3.1 Single `FocusContext`, `RtFocusWord(AtomicU32)` & Deterministic Frame Tick

Legacy `livesp16` suffered from `12+` competing rack/scene projections (`previewRack`, `focusedScene`, `deviceMatrixRack`, `globalSceneCursor_`, `feedScene_`, `Engine::focusedRack_`) and an inverted `GuiHost::frame()` loop that projected `UiState` *before* `InputRouter` updated focus (`R-3`), guaranteeing `>= 1` frame of stale LCD state and causing `DEL`/`DUP`/Mute to hit Rack 1 while displaying Rack 5.

**`SP16:LIVE v3` eliminates this split-brain structurally via two SSOT mechanisms:**
1. **`FocusContext` (`sp16-core::focus`) + Packed `RtFocusWord(AtomicU32)` (`#[repr(align(64))]`):**
   - Exact bit-level layout (compile-time asserted `union == u32::MAX`, zero gaps, zero overlap):
     - `[3:0]` (`0x0000_000F`): `focused_rack` (`0..=15`, **never** `-1`, **never** falls back to `playing_rack`)
     - `[7:4]` (`0x0000_00F0`): `selected_track` (`0..=15`)
     - `[10:8]` (`0x0000_0700`): `pad_mode` (`0..=7`)
     - `[12:11]` (`0x0000_1800`): `rack_layer` (`0..=3`)
     - `[13]` (`0x0000_2000`): `pads_captured` (`bool`)
     - `[14]` (`0x0000_4000`): `pads_silent` (`bool`)
     - `[31:15]` (`0xFFFF_8000`): `epoch` (`17`-bit wrapping generation counter)
   - Core 2 SPI reader unpacks `RtFocusWord` (`Acquire`) in one lock-free load on every `3 ms` frame and stores the originating rack into `pressed_rack[16]` on every `NoteOn`, guaranteeing paired `NoteOff` even if focus or `pads_captured` changes mid-hold (`R-1` closure).
2. **Deterministic 5-Step Frame Tick (Pure Elm/TEA):**
   `1. Drain HW/UI input events -> 2. update(&mut AppModel, UiMsg) (bumps FocusContext::epoch, publishes RtFocusWord + SPSC RtCmd) -> 3. Publish immutable AppSnapshot -> 4. Pure view(&AppSnapshot) -> RenderPlan + LampFrame -> 5. sp16-render + Core 2 SPI LampFrame`.

### 3.2 Complete `FocusContext` & `RtFocusWord` Routing Table Across All Screens & Sheets

| Surface / Sheet | `FocusContext` State | `RtFocusWord` Bits (`rack_layer` / `pad_mode` / `silent`) | Physical `PAD 1..16` Target | `STEP 1..16` Target | `Selector` Turn / `K1–K6` Default Binding |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **1. Home Global (`[RACKS 4×4]`)** | `focused_rack = R`, `rack_layer` = Rack overview | `rack_layer=RACK` (`pads_silent=0` or `1` if `MUTE`/`SILENT`) | Rack `1..16` (`Pad N` focuses/triggers or mutes/solos `R_N`, **explicit `rack = N-1`!**) | Active `(focused_rack, selected_track, active_pattern, shown_bar)` | **Turn:** Move Rack focus cursor.<br>**K1–K6:** `RACK VOL, PAN, SEND A, SEND B, FILTER, SWING`. |
| **2. Home Focused (`[TRACKS 4×4]`)** | `focused_rack = R`, `selected_track = T` | `rack_layer=TRACK`, `focused_rack=R` | Track `T01..T16` of **exact `focused_rack = R`** (`Slice`/`Scale` route to `(R, T)`) | `(R, T, active_pattern, shown_bar)` | **Turn:** Select Track `T`.<br>**K1–K6:** `TRK VOL, PAN, SEND A, SEND B, CUTOFF, SWING`. |
| **3. Track View (`[TRK]`)** | `focused_rack = R`, `selected_track = T`, `selected_fx_slot` | `rack_layer=TRACK`, `focused_rack=R`, `selected_track=T` | Performance-free on `(R, T)` (Normal/Slice/Scale/Mute; never leaves screen) | `(R, T, active_pattern, shown_bar)` + `HOLD STEP` P-locks | **Turn:** Focus `[SRC]->[ADSR]->[LFO]->[FX1]->[FX2]->[FX3]`.<br>**K1–K6:** Focused node params (`FX1..3` bound independently!). |
| **4. Mixer (`[RACKS 1-16]`)** | `focused_rack = R`, `mixer_layer = Racks` | `rack_layer=RACK` (`MUTE` acts on Racks) | Rack `1..16` mute/solo or audition | `(R, T, active_pattern, shown_bar)` | **Turn:** Select strip `R01..R16` / `SND A/B` / `MST`.<br>**K1–K6:** `LEVEL, PAN, SEND A, SEND B, OUT ROUTE, HP CUE`. |
| **5. Mixer (`[Rxx · TRACKS]`)** | `focused_rack = R`, `selected_track = T`, `mixer_layer = Tracks` | `rack_layer=TRACK`, `focused_rack=R` (`HOLD SCENE+Pad R` swaps `R` live!) | Track `1..16` of `R` (mute/solo or audition) | `(R, T, active_pattern, shown_bar)` | **Turn:** Select Track strip `T01..T16`.<br>**K1–K6:** `LEVEL, PAN, SEND A, SEND B, OUT ROUTE, HP CUE`. |
| **6. FX & Buses (`[FX]`)** | `focused_rack = R`, `selected_track = T`, `selected_fx_slot = FxSlotTarget` | Preserves active layer/focus (`0` accidental jumps) | Performance / Mute per active layer | `(R, T, active_pattern, shown_bar)` | **Turn:** Navigate slot/bus row.<br>**K1–K6:** Focused `FxSlotTarget` params (`Track \| Rack \| SendA \| SendB \| Master`). |
| **7. Sequencer (`[SEQ]` / `PATTERN`)** | `focused_rack = R`, `selected_track = T`, `selected_pattern = P`, `shown_bar` | `rack_layer=TRACK` (`pads_silent=1` while `PATTERN` held) | Audition `T01..T16` / slices / scale notes of `R` | Toggle triggers `1..16` (`shown_bar`), `HOLD STEP S` P-Lock, or `end_step` in Length mode | **Turn:** Scroll motion lane / `HOLD PATTERN` cycles `SCOPE`.<br>**K1–K6:** `VEL, PROB, MICRO, RETRIG, LEN, SWING` (or `P-LOCK STEP S`). |
| **8. Arranger (`[SONG]`)** | `selected_row`, `focused_rack = R` (pattern tile cursor) | `rack_layer=TRACK` or `RACK` | Performance/mute per active layer | Pattern length / step edit on focused cell | **Turn:** Scroll Song Rows `1..999`.<br>**K1–K6:** `ROW SEL, RACK PAT, REPEATS, BPM OVR, ROW MOVE, QUANTIZE`. |
| **9. Sampling (`SAMPLING`)** | `sound_target = {R, T}`, `sampling_tab` | `pads_captured=1` during live rec pad-slice preview if armed | Live pad audition / slice mark on `(R, T)` | Transport / rec bar indicators | **Turn:** Waveform H-zoom / cursor (`SHIFT` = V-zoom).<br>**K1–K6:** `START, END, THRESH, LEN, MON, GAIN`. |
| **10. `SampleBrowser` (Live Kit-Build)** | Immutable `SoundTarget { rack: R, track: T }` | `rack_layer=TRACK`, `focused_rack=R`, `selected_track=T` | **`PAD 1..16` updates `SoundTarget.track` & auditions live WITHOUT closing browser!** (`HOLD SCENE+Pad R` updates `rack`) | `(R, T, active_pattern, shown_bar)` | **Turn:** Scroll folder/file list.<br>**K1–K6:** `PREVIEW VOL, PITCH, FILTER, ROOT, SORT, TYPE`. |
| **11. `FxPickerSheet` (Sole FX Modal)** | Immutable `FxSlotTarget { scope, rack, track, slot }` | Preserves background playback & pads (`0` interruption) | Background audition on `(R, T)` | Background step editing uninterrupted | **Turn:** Scroll `2`-col FX grid (`ALL\|STOCK\|STUDIO\|PLUGIN`).<br>**K1–K6:** `SCOPE, CATEGORY, SORT, PREVIEW/INFO, -, -`. |

*(Surface 10 of the top-level chrome, `Utility [⚙]` / `SHIFT + HOME`, locks hardware/system settings and `5`-point fullscreen `DSX1128` Touch Calibration; during 5-point calibration capture, `pads_silent = 1` prevents stray audio triggers.)*

### 3.3 Single `FxPickerSheet` & 3 Independent Track FX Slots (`FX1 | FX2 | FX3`)

Legacy `livesp16` failed on real units (`R-5`, `R-6`) because:
- Three incompatible pickers existed (`FxSelectPopup`, legacy `GridPopup` via `EffectPanel::openChainSelectGrid()` lacking `STOCK/STUDIO/PLUGIN` tabs and `OFF/NONE`, and split `fx.pluginSelect`).
- `FxSelect.cpp` checked `isDeviceHostScreen(id)` (`"device.matrix" || "device.fx"`), which returned `false` when launched from `"track.menu"`, causing `FX2` and `FX3` taps to fall back to `shownSlot() == FxSlot::Fx1` and overwrite Slot 1!

**Binding v3 Resolution (`INV-V3-08`, `INV-V3-09`):**
1. **Typed Target Everywhere (`FxSlotTarget`):** Every FX open/commit/bypass/remove/swap command carries an explicit `FxSlotTarget`:
   - `Track { rack: RackId, track: TrackId, slot: FxSlotId }` (`FX1..FX3`)
   - `RackBus { rack: RackId, slot: FxSlotId }` (`FX1..FX3`)
   - `SendBus { bus: SendBusId, slot: FxSlotId }` (`SendA`/`SendB`, `FX1..FX3`)
   - `Master { slot: FxSlotId }` (`FX1..FX4`)
   Implicit screen-ID slot inference (`shownSlot()`) is **impossible by type construction**.
2. **Sole `FxPickerSheet` App-Wide:**
   - Anchored below the `52 px` Header (`y = 52..415`), rendering the exact immutable target breadcrumb (`FX PICKER · R02·T04·FX2`, `SEND A·FX1`, `MASTER·FX3`), `[BYPASS]`, `[REMOVE]`, `[CLOSE ✕]`, scope tabs **`[ALL | STOCK | STUDIO | PLUGIN]`** (with inline `armhf` CLAP FX list), and category filter chips (`FILTER | DYN | EQ | DELAY | REVERB | MOD | DRIVE | UTIL`).
3. **3 Independent Track FX Slots (`[SRC]->[ADSR]->[LFO]->[FX1]->[FX2]->[FX3]`):**
   - Each slot has independent load, bypass, `[< SWAP]` / `[SWAP >]` / drag-reorder, and `[REMOVE]`, backed by **`~10 ms` (`441`-sample) equal-power crossfade** on reorder/hot-swap and `0` RT heap allocations (`RetireQueue` frees retired slots off-RT).

### 3.4 Native `1:1` `800×480` Chrome vs `1280×768 × 0.625` & Mesa `etnaviv` Rendering

| Visual / GPU Decision | Transitional v2 C++20 (`ADR-TWL-10` / Legacy) | Binding v3 Rust (`PRD-SP16LIVE-V3-RUST` / `ADR-V3`) | Engineering Rationale |
| :--- | :--- | :--- | :--- |
| **Canvas Coordinate System** | `1280×768 lpx` downscaled `0.625×` onto `800×480 px` physical LCD | **Native `1:1` `800×480 px` integer pixels** (`4 px` base grid) | Eliminates sub-pixel font blurring on RGB565 LVDS and guarantees `>= 44×40 px` touch targets and `>= 13/15/18 px` legible text under dark booth lighting (`INV-V3-06`). |
| **3-Region Chrome Split** | `80 lpx` header + `592 lpx` body + `96 lpx` footer (downscaled `50 + 370 + 60 px`) | **`52 px` Persistent Header + `364 px` Workspace + `64 px` Footer (`20 px` owner + `44 px` K1–K6)** | `52 px` Header (`y = 0..51`) is NEVER hidden (except fullscreen 5-point Touch Cal); `6 × 131×44 px` footer columns give tactile tap-to-reset accuracy (`INV-V3-05`, `INV-V3-07`). |
| **GPU Backend & VBO Ring** | Proprietary `3.0.101` `galcore` (`SZ_16M = 16 MiB`), `libGAL-fb`/`libEGL-fb` | Mainline `6.12` **`imx-drm` (`/dev/dri/card0`) + `etnaviv` (`/dev/dri/renderD128` `GC2000 rev 5108`)** via Mesa `kmsro` | Eliminates `ERR-12` `galcore` `BUG_ON` and `SZ_16M` fragmentation; **`3 × 128 KiB` streaming VBO ring** avoids GPU-read reuse stalls (`5.1 -> 1.4 ms/frame`). |
| **Partial Swap / DDR Bandwidth** | Full framebuffer swaps (`FB_MULTI_BUFFER=2`) | **`eglSwapBuffersWithDamageKHR`** over `RenderPlan::dirty_rects` (max `16` coalesced `RectI16` rects) | Cuts GL time `1.4 -> 0.96 ms/frame` and DDR bandwidth `398/146 -> ~300/72 MB/s`, leaving SDMA audio IRQs uncontended (`~6 µs/block` penalty). |

---

## 4. Live-Stage Audio, Concurrency, Memory & Durability Trade-Offs

### 4.1 4-Core Pinning Matrix & `NO_HZ_FULL` Syscall Discipline (`i.MX6Quad @ 996 MHz`)

| Core | Kernel Mode / Policy | Pinned Threads & IRQs | Trade-Off & Measured Justification |
| :---: | :--- | :--- | :--- |
| **Core 0** | `SCHED_OTHER` (nice `0`) | `main-ui-store`, `background-io`, `net-pdjl` (`eth0` `UDP 50000–50002`, `SO_RCVBUF = 64 KiB`, `<= 200 pkt/5 ms`) | Isolates Elm/TEA `update()`/`view()`, GLES2 `etnaviv` @ `59.5 Hz`, FAT32 `AtomicFs`, and network storms away from RT audio and SPI polling. |
| **Core 1** | `SCHED_OTHER` / `SCHED_FIFO` + `sp16-audio-irqs` | SDMA (`20ec000.dma-controller`) + SSI IRQs; lazy **`fork-join-w0` (`FIFO 80`)**; **`disk-streamer` (`FIFO 45`)**; `clap-main-worker` (`SCHED_OTHER`) | Keeping SDMA/SSI IRQs on Core 1 leaves Core 3 `100%` IRQ-free. Lazy futex wake on `fork-join-w0` only when **`eligible_tracks >= 4 && active_voices > 0`** avoids the `20–35 µs/block` idle-wakeup tax; `100 µs` join spin falls back cleanly inline to Core 3 if preempted. |
| **Core 2** | `SCHED_FIFO 50..90` | `panel-spi` (`FIFO 90` w/ bounded `3 ms` sleep + `XREADY2`), `midi-io` (`FIFO 75`), `strip-spi` (`FIFO 70`), `dac7811-slew` (`FIFO 50`) | Moves `panel-spi` off Core 0 (stock ran Core 0 `FIFO 98`) with mandatory bounded `3 ms` sleep so Core 0 UI and `sp16-wdog` (`FIFO 99`) never starve (`0` all-`00` blocks, `<= 1` bad CRC / `10k` frames). |
| **Core 3** | **`nohz_full=3 rcu_nocbs=3`**, `SCHED_FIFO 95`, `>= 1 MiB` stack | **`audio-rt` ONLY** (`64`-frame blocks @ `44.1 kHz` = `1,451.25 µs`) | `NO_HZ_FULL` context tracking costs `1,837 ns` per null syscall on Core 3 (vs `467–470 ns` under `NO_HZ_IDLE`). Bounding Core 3 to **`<= 7` syscalls/block** (`<= 1` `clock_gettime` + `<= 6` raw ALSA ioctls) caps tracking overhead at **`< 14 µs` (`< 1%` of block)** while gaining `100%` isolated tickless audio. |

### 4.2 DSP Budget, `GlobalVoicePool(64)`, FX-Owned `TailState` & `SelectorFade`

```text
  Audio Block (64 frames @ 44.1 kHz = 1,451.25 us)
   ├─► DspBudgetGovernor: rolling p99 > 80% -> Amber Warning | >= 85% -> Block heavy FX/CLAP (0 XRUNs)
   ├─► GlobalVoicePool (64 stereo voices): 4-tier steal (same choke -> quietest release -> oldest non-focused -> oldest) + 16-sample fade
   ├─► MutedRackZeroCost: energy < -90 dBFS for 4 blocks -> active_racks_mask[r] = 0 (0% DSP CPU, PPQ stays LOCKED)
   ├─► FxProcessor::process_block() -> TailState:
   │     Active -> TailRemaining(u32) -> Sleeping (ONLY when in < -96 dBFS AND tail == 0 -> eliminates 5.8 ms blind cutoff!)
   └─► 2D OutputRouter [[OutputRoute; 16]; 16]: 64-sample equal-power SelectorFade on route/mute switch
```

1. **Why FX-Owned `TailState` Replaces Global `5.8 ms` Blind Sleep:** Legacy `MixerProcess` silenced whole tracks after a blind `5.8 ms` output threshold, swallowing reverb and delay tails and prematurely culling `CLAP` synths. In v3, every `FxProcessor` owns its `TailState` (`Active | TailRemaining(u32) | Sleeping`) and only sleeps once input peak `< -96 dBFS` **and** internal delay/reverb/CLAP tail decays `< -90 dBFS` — saving `~360 µs/block` of idle CPU with zero tail clipping.
2. **Consumer-Acked `StreamRing` (`16 × 4,096` frames = `512 KiB`):** Eliminates legacy `StreamRing::resetAfterSeek()` cross-thread races (`R` bug #6) by separating `write_pos`, `read_pos`, and `read_ack: AtomicU32` — Core 1 `disk-streamer` never overwrites frames until Core 3 finishes reading and advances `read_ack`.
3. **Single Hardware Prophet-6 DSF Arbitration (`ERR-11`, `RED-01`):** `AfsOwner` (`None | Master | Rack(u8) | Track { rack, track }`) enforces `maxActive = 1` project-wide. Attempting to engage `Prophet-6` on a second target presents an atomic `[Cancel] / [Move Here]` modal executing a `256`-sample clickless crossfade without tearing down `SSI3` (`RED-09`). `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) stays locked at `0` (`GPIO_V2` with zero public setter), `DAC7811` clamps strictly `[4..3276]` (`0x0085d450` LUT + `>= 50 ms` IIR slew, `0x1000 | code` MSB), and digital DSF applies `sendGain=0.5f`, `returnGain=2.1672f`, `180°` negate, strictly signed ping correlation (no `abs()`/`fabs()`), and `36`-sample net lag metadata without forced global PDC.

### 4.3 `1 GiB` (0-Swap) `MemoryBudget`, FAT32 `6`-Phase WAL & `ManuallyDrop` CLAP Quarantine

| Durability / Memory Mechanism | Legacy Defect Eliminated | Binding v3 Contract |
| :--- | :--- | :--- |
| **`MemoryBudget` (`1,024 MiB`, `0` swap)** | Uncoordinated `SamplePool` / `.prj` ValueTree allocations (`6.6 GiB` OOM crash) & Linux OOM-killer mid-set. | **`832 MiB` App** (`448` SamplePool + `128` CLAP + `64` Undo + `64` FX/DevicePool + `64` Import + `32` UI + `32` Core) + **`192 MiB` OS/DRM/Mesa/OOM** = `1,024 MiB`. Atomic CAS `BudgetGuard<'_>` before allocation; `/proc/self/statm` drift check at `784 MiB` (`94%`) locks down rogue CLAP/sample loads without stopping audio; `.prj`/`vltrgzip` inflate capped inside loop at `64 MiB`. |
| **FAT32 `6`-Phase `B.commit` WAL (`AtomicFs`)** | `saveBundle()` ran `carryOver()` before `.bak` recovery; `unlink()` on FAT32 torn renames freed live cluster chains; `rack-01.cbor` shadowed `scene-01.cbor`. | Mandatory **pre-read `recover()` BEFORE `carry_over()`**; `PRE_RECOVER -> STAGING -> SEAL -> MOVE_OLD -> INSTALL -> CLEAN -> COMMITTED` with `fsync(file_fd) + fsync(dir_fd)`; torn renames moved aside to `B.orphan-*` (**never `unlink()`'d**); **`rack-*.cbor` banned (`SchemaConflict`)**; `>= 256 MiB` eMMC free floor (`statvfs`); `mountinfo` `,ro,` guard; `StorageLease` refuses raw `/dev/mmcblk0` export and `MNT_DETACH`. |
| **`ManuallyDrop<Library>` CLAP Quarantine** | `dlclose()` on wedged plugins triggered UAF `SIGSEGV`; `softfp` vs `armhf` ABI mismatch; USB swap TOCTOU before `dlopen()`. | `O_NOFOLLOW` + **sealed `memfd_create`** (`SHA-256` + ELF32 `armhf`/VFPv3-D32/`clap_entry` preflight) + out-of-process **`sp16-clap-probe`** (`RLIMIT_AS=128 MiB`, `RLIMIT_CPU=2 s`). Broken plugins enter immortal `ManuallyDrop<Library>` quarantine permanently charged to the `128 MiB` CLAP budget; Core 3 enforces `3`-overrun / `10 ms` / `5`-NaN auto-bypass + `KeepDenormalMode` + `sp16_neon_scrub_nonfinite_f32()`. |

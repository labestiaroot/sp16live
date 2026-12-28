# ADR-V3-ARCHITECTURE-AND-CRATES — SP16:LIVE v3 Frozen Architecture, Crate DAG, Linux 6.12 Runtime Contract & M0–M3 Vertical Roadmap

- **Status:** `FROZEN` (Wave 0 Architecture Seal — Binding Design Baseline)
- **Date:** `2026-12-26`
- **Author:** `chief-architect` (Tier S)
- **Repository & License:** **`labestiaroot/sp16live`** (public `AGPL-3.0-only`, repo root `/` = Rust workspace root)
- **Target Product:** **SP16:LIVE v3** — Clean-slate **`AGPL-3.0-only` Rust** `16×16` groovebox OS
- **Target Hardware:** Pioneer DJ TORAIZ SP-16 (`DWX3864`, NXP `MCIMX6Q5EYM10AD` i.MX6Quad 4-core Cortex-A9 @ `996 MHz`, `VFPv3-D32 + NEON`, `1 GiB` DDR3, `0` swap, `PL310` `1 MiB` L2)
- **Target Kernel:** **Mainline Linux 6.12 LTS ONLY** ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel), **`BOOT-CONTRACT v0.2`** + Tristan's `sp16boot`)
- **Ecosystem Alignment:** Targets **Mainline Linux 6.12 LTS** exclusively (shared `sp16-hal` `src/linux612/` backend usable across **SP16:LIVE**, **DriftOS**, and **Ember16 / sp16-app**; zero dual-kernel `3.0.101` compatibility inside v3)
- **Clean-Room & Security Policy:** `INV-FW-03` (zero `dm-crypt` keys/names, zero RFC 1918 IPs — `${SP16_IP}` or `169.254.16.16/16` only, zero host absolute paths — `${WORKSPACE_ROOT}` / `${CARGO_TARGET_DIR}` only)
- **Sibling Frozen Specs:** [`PRD-SP16LIVE-V3-RUST.md`](./PRD-SP16LIVE-V3-RUST.md) · [`THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) · [`SP16-HARDWARE-TRUTH-612.md`](./SP16-HARDWARE-TRUTH-612.md) · [`LEGACY-BUGHUNT-LESSONS.md`](./LEGACY-BUGHUNT-LESSONS.md)

---

## 0. Verified Linux 6.12 Boot, Bundle & Hardware Contract (`BOOT-CONTRACT v0.2`)

### 0.1 Initramfs & `sp16-app-init.sh` Handover Contract
- `newkernel` boots a static `initramfs` (`<= 8 MiB`) with **no `/lib/libc.so.6`, no Mesa, and no `/usr/share/alsa/alsa.conf`** in `/`.
- `sp16-app-init.sh` executes as PID 1:
  1. Verifies/starts `sp16-wdog` keeper (`WDOG1`; **app MUST NEVER open `/dev/watchdog`**).
  2. Asserts `SP16_ZERO_FLASH_OK` (no `/dev/mtd*`, `/dev/ubi*`, or `/dev/mmcblk0*` mounted RW before app start).
  3. Mounts USB or internal `/dev/mmcblk0p1` (`vfat`, `rw,noatime,umask=022`) at `/mnt/sp16`.
  4. Releases `imx_ipu_v3.boot_display_hold_ms` and clears progress bands before app launch.
  5. Brings up `eth0` (`LAN8720A-CP`) asynchronously in the background (`sp16_ip=` early CIDR, then DHCP `udhcpc -n -t 3 -T 2`, else `169.254.16.16/16` link-local). Apps MUST tolerate `eth0` IP appearing or changing after startup.
  6. Validates `apps/sp16live/app.ini` (`key=value`, values `<= 255` bytes, `kernel=6.12`, `exe=launch.sh`, `data=sp16live`), sets `APP_HOME`, and exports:
     - `BOOTMENU_UNIT` (`sp16`), `BOOTMENU_APP_ID` (`sp16live`), `BOOTMENU_APP_DIR`, `BOOTMENU_STICK`, `HOME`, `BOOTMENU_KERNEL=6.12`.
  7. Launches `exec setsid /bin/sh "$APP_DIR/$EXE" $ARGS` with stdout/stderr capped at `1 MiB` (`/run/sp16-app.log`).
  8. Resets `k612.boots = 0` atomically after `GOOD_SEC=10` seconds of live execution.
  9. On app exit (or `PF_EXITING` / `SIGKILL`), arms the `60 s` watchdog deadline, reads `/run/sp16-next` (`menu` or `poweroff` per `BOOT-CONTRACT v0.2`), syncs, runs `mount -o remount,ro /mnt/sp16`, flushes the block device cache (`sp16-wdog --flush`), and triggers WDOG1 `1 s` reset (`25–39 s` measured round-trip).

### 0.2 Self-Contained `apps/sp16live/` Bundle Contract (`armv7-unknown-linux-gnueabihf`)
- **Target Triple:** **`armv7-unknown-linux-gnueabihf`** (Rust Tier 2 with Host Tools, **100% stable Rust**, full `std`, hard-float ABI — measured **`~20%` faster DSP** than `softfp` on SP-16 silicon: `365.1 µs` vs `448.0 µs` per 64-frame block).
- **Runtime ABI Floor:** Debian Bookworm `armhf` (**glibc `2.36`**), enabling native `dlopen()` for both Mesa `etnaviv_dri.so` (`26.2.8`) and external `armhf` `.clap` plugins.
- **Exact Bundle Layout (`<= 16 MiB` total libs + binary budget):**
  ```text
  ${BOOTMENU_STICK}/apps/sp16live/
  ├── app.ini                      # name=SP16:LIVE v3, kernel=6.12, exe=launch.sh, data=sp16live
  ├── launch.sh                    # POSIX sh entrypoint invoking bundled dynamic linker
  ├── sp16live                     # Stripped release ELF32 armhf binary (crate: sp16-app)
  ├── SHA256SUMS.txt               # Verified pre-launch integrity manifest
  ├── share/
  │   └── alsa/alsa.conf           # Minimal ALSA hw: card-name config (initramfs lacks /usr/share/alsa)
  └── lib/                         # Closed DT_NEEDED closure (~6-10 MiB Bookworm armhf)
      ├── ld-linux-armhf.so.3
      ├── libc.so.6
      ├── libm.so.6
      ├── libpthread.so.0
      ├── librt.so.1
      ├── libdl.so.2
      ├── libgcc_s.so.1
      ├── libstdc++.so.6           # Required by Mesa etnaviv_dri.so and C++ .clap plugins
      ├── libasound.so.2
      ├── libdrm.so.2
      ├── libgbm.so.1
      ├── libEGL.so.1
      ├── libGLESv2.so.2
      ├── libglapi.so.0
      ├── libexpat.so.1
      ├── libz.so.1
      ├── libzstd.so.1
      └── dri/
          └── etnaviv_dri.so
  ```
- **Exact `apps/sp16live/app.ini`:**
  ```ini
  name=SP16:LIVE v3
  description=SP16:LIVE v3 16x16 Groovebox OS (Linux 6.12 LTS)
  kernel=6.12
  exe=launch.sh
  data=sp16live
  ```
- **Exact `apps/sp16live/launch.sh`:**
  ```sh
  #!/bin/sh
  set -eu
  export LIBGL_DRIVERS_PATH="$BOOTMENU_APP_DIR/lib/dri"
  export EGL_PLATFORM="gbm"
  export ALSA_CONFIG_PATH="$BOOTMENU_APP_DIR/share/alsa/alsa.conf"
  export RUST_BACKTRACE="1"
  exec "$BOOTMENU_APP_DIR/lib/ld-linux-armhf.so.3" \
      --library-path "$BOOTMENU_APP_DIR/lib" \
      "$BOOTMENU_APP_DIR/sp16live" "$@"
  ```
- **Exact `sp16live` Clean Exit Sequence:** `TX[102]=1` hard mute -> `RED-09` ALSA slave-first teardown -> `MIDI_PASS=0` -> restore `pwm-backlight.1` user brightness -> `DRM_IOCTL_DROP_MASTER` + GBM teardown -> flush `AtomicFs` `.sixteen` CBOR v2 + config (`fsync`) -> write `"menu"` (or `"poweroff"` on confirmed power-key standby) to `/run/sp16-next` -> `exit(0)`.

### 0.3 Verified Linux 6.12 Hardware Interfaces & Survival Invariants
| Subsystem | Linux 6.12 Interface | Mandatory Invariant / Measured Silicon Rule |
| :--- | :--- | :--- |
| **Front Panel MCUs M1/M2** | `/dev/spidev0.1` (`ECSPI1` CS1 native `SS1`, `SPI_CS_WORD`, **PIO only — NO SDMA**), `GPIO5_IO31` (`XREADY2`) | `mode 1`, `1.5 MHz`, `32-bit` words with userspace `swab32`, `128 B` every `3 ms` on **Core 2 (`SCHED_FIFO 90` w/ bounded sleep)**. Prime `XREADY2` with 1 TX frame; check toggle before each transfer (prevents `1.01 s` all-`00` blocks). `TX[0]=0x02`, `RX[0]=0x01`, `CRC-16/X-25` LE at `124..125`, `TX[0x77]=0xAA`, `TX[1..96] <= 74`, `TX[110] in 1..4`, `TX[0x66] bit 0 = hard mute`, `TX[0x67] bit 0 = standby`. `POWER` key = `RX[5] bit 4` active-LOW (`>= 50 ms` debounce). **NEVER select CS0** (updater MCU). |
| **Resistive Touch (`DSX1128`)** | Panel SPI `RX[0x2C..0x2F]` | Big-endian 16-bit raw 10-bit `X, Y` (`0..1023`), no pen-down flag (idle `~4,3`). Require calibrated bounds + `4`-sample (`12 ms`) steady debounce (`jumpMax = 48`) + affine transform (`|det| >= 1e-6`). |
| **Touch Strip (`AD7147`)** | `/dev/spidev2.0` (`ECSPI3` CS0 native `SS0`), `GPIO4_IO25` (`cdc_pcon=1`), `GPIO4_IO28` (INT) | `mode 3`, `1.5 MHz`, `32-bit` words, **one register per CS frame** (`(0xE000\|addr)<<16\|data` write, `0xE400\|addr` read). **NEVER issue `0x40017006UL` (`CDC-SPI-32` 2 s stall)**. Position `0..127`, two-finger & big-touch flags. |
| **Analog Filter (`DAC7811` + DSF)** | `/dev/spidev4.0` (`ECSPI5` CS0), `GPIO_V2` named line `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) & `LMT_xOFF_ON` (`GPIO5_IO06`, pin `134`) | `mode 1`, `1.5 MHz`, `16-bit` MSB-first wire word **`0x1000 \| clamp(code, 4, 3276)`** (`0x0085d450` LUT + `50 ms` IIR slew). Digital DSF conditioning: `sendGain = 0.5f`, `returnGain = 2.1672f`, `180°` negate, signed ping correlation, `36`-sample net lag metadata (no forced PDC). `ERR-11`: `SEL_xDSF_THRU` boots `0` and stays `0` permanently in normal runtime. |
| **GPIO & Watchdog** | `/dev/gpiochip*` (`GPIO_V2` ioctl by line name) | **NEVER** touch `GPIO3_IO29` (pin `93`, `SABRESD_POWER_OFF` power latch). **NEVER** open `/dev/watchdog` (`sp16-wdog` owns it). Reset `MIDI_PASS` (`GPIO1_IO05`) to `0` on exit. |
| **Triple-SSI Audio (`imx-sp16`)** | ALSA card names: `hw:ak4458audio,0`, `hw:ak4452audio,0`, `hw:ak4452audio,1`; `sp16-audio-irqs` | `PLL4` bypassed to `45.1584 MHz` (`1024 fs`, `44,099.86 Hz` measured). **NEVER re-rate PLL4**, **NEVER restore `alsactl` mixer state** (corrupts AK4458 short-delay filter), **NEVER call `snd_pcm_link()`**. `SSI1` (`ak4458audio,0`): `16ch S16_LE TDM256` even slots (`12/14`, `8/10`, `4/6`, `0/2`); `SSI2` (`ak4452audio,0`): clock master `2ch S24_LE`; `SSI3` (`ak4452audio,1`): slave of `SSI2`, `2ch S24_LE`. **`RED-09` slave-first teardown:** `ak4452,1 capture -> ak4452,1 playback -> ak4452,0 capture -> ak4452,0 playback -> ak4458,0 playback`. Single-FIFO SDMA + `newkernel` patch 0006. |
| **Display, GPU & Backlight** | `/dev/dri/card0` (LVDS `CWX4352`), `/dev/dri/renderD128` (`etnaviv` GC2000 rev 5108), `/sys/class/backlight/pwm-backlight.1/brightness` | `800×480` (`1056×525` @ `59.5 Hz`, `33 MHz` pclk, SPWG 18-bit, HSYNC/VSYNC active-LOW, DE active-HIGH). **NEVER** touch `/sys/class/backlight/backlight*` (`INV-MS-BL`). Calibrated PWM steps: `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`. **NEVER** read GPC PGC `0x020DC260+` or powered-off GPU regs; **NEVER** leave `ETNA_MESA_DEBUG=perf` set. |
| **MIDI (DIN + USB-B)** | ALSA RawMIDI: `serdev` UART2 DIN MIDI + Epson `S1R72V27` USB-B gadget (`2b73:0015` `"PIONEER DJ TSP-16 MIDI"`) | Open by ALSA card/port name (never hardcoded card index). `31,250` baud pacing + `50 ms` stale clock drop. |
| **Ethernet & Storage** | `eth0` (`LAN8720A-CP`, `100Base-TX` IPv4), FAT32 `${BOOTMENU_STICK}` | Pro DJ Link `UDP 50000–50002` using subnet broadcast + `IP_MULTICAST_IF=eth0`. **`ZERO-FLASH`:** never open `/dev/mtd*`, `/dev/ubi*`, raw `/dev/mmcblk0*`, `/dev/subucom_spi0.0`, or `/dev/ttymxc1`. |
| **Memory Lock (`ERR-12`)** | `mlockall(MCL_CURRENT)` | Call **`mlockall(MCL_CURRENT)`** exclusively; **`MCL_FUTURE` is permanently forbidden**. |

---

## 1. Workspace Layout (`/` = `labestiaroot/sp16live`) & Exact 10-Crate Acyclic DAG + 2 C11 Libs

### 1.1 Directory Topology
```text
/ (labestiaroot/sp16live — Rust Workspace Root, Edition 2021, 100% stable Rust)
├── Cargo.toml                          # Workspace manifest + shared [workspace.lints]
├── Cargo.lock                          # Committed SSOT lockfile
├── clippy.toml                         # Disallowed RT methods/types & lint caps
├── rust-toolchain.toml                 # Pinned stable channel + armv7-unknown-linux-gnueabihf target
├── AGENTS.md                           # Self-contained agent constitution (zero local PC MCP deps)
├── HANDOFF.md                          # Binding M0->M3 execution handoff
├── .agents/rules/                      # Scoped Rust/6.12 + ecosystem naming rules
├── docs/00-inception/                  # Frozen Wave 0 SSOT specifications + hardware truth
├── native/
│   ├── sp16-hal-612/                   # C11 Lib #1 compiled via cc crate in sp16-hal-sys/build.rs (no CMake)
│   │   ├── include/sp16_hal_612.h      # Canonical C11 ABI (+ sp16_hal_rt_set_cpu_affinity)
│   │   └── src/{sp16_hal_612.c, sp16_hal_hw_612.c}  # Linux 6.12 C11 HAL (GPIO_V2, spidev, ALSA, DRM, RawMIDI, FAT32)
│   └── sp16-neon/                      # C11 Lib #2 (~400 LOC): ARMv7 NEON + portable scalar fallback
│       ├── include/sp16_neon.h
│       ├── src/sp16_neon_fp.c          # FPSCR.FZ|DN RMW (0x0300_0000), peak/RMS, NaN/denormal scrub
│       ├── src/sp16_neon_mix.c         # Gain/pan/SelectorFade/sum/soft-clip (4x f32x4 unrolled)
│       ├── src/sp16_neon_filter.c      # SVF / 2-pole biquad block kernels + Prophet-6 gain/invert
│       └── src/sp16_neon_resample.c    # Hermite4 + 16-tap Kaiser-windowed Sinc16 fractional pitch resamplers
├── packaging/
│   └── sp16live-bundle/                # Bookworm armhf bundler, app.ini, launch.sh, alsa.conf
├── tests/                              # Forensic integration, E2E, fault-injection & mutation suites (SoD)
└── crates/
    ├── sp16-core/                      # Crate 1 (Tier 0, #![no_std], forbid(unsafe_code))
    ├── sp16-hal-sys/                   # Crate 2 (Tier 0, #![no_std], FFI to libsp16_hal.a)
    ├── sp16-dsp/                       # Crate 3 (Tier 1, #![no_std], FFI to libsp16_neon.a)
    ├── sp16-seq/                       # Crate 4 (Tier 1, #![no_std], forbid(unsafe_code))
    ├── sp16-model/                     # Crate 5 (Tier 1, std, forbid(unsafe_code))
    ├── sp16-ui/                        # Crate 6 (Tier 2, std, forbid(unsafe_code))
    ├── sp16-audio/                     # Crate 7 (Tier 2, std, deny(unsafe_code), bounded RT/CLAP FFI modules)
    ├── sp16-render/                    # Crate 8 (Tier 3, std, forbid(unsafe_code), safe gles2.rs)
    ├── sp16-app/                       # Crate 9 (Tier 4 bin: sp16live, std, forbid(unsafe_code))
    └── sp16-sim/                       # Crate 10 (Tier 4 bin: sp16-sim, std, forbid(unsafe_code))
```

### 1.2 Exact Acyclic 10-Crate DAG (Strictly Layered `T_i -> T_j`, `j < i`)

```mermaid
flowchart TD
    subgraph T0["Tier 0 (Zero Crate Deps)"]
        CORE["sp16-core (#![no_std], forbid unsafe)"]
        HALSYS["sp16-hal-sys (#![no_std], C11 libsp16_hal.a)"]
    end
    subgraph T1["Tier 1"]
        DSP["sp16-dsp (#![no_std], C11 libsp16_neon.a)"]
        SEQ["sp16-seq (#![no_std], forbid unsafe)"]
        MODEL["sp16-model (std, forbid unsafe)"]
    end
    subgraph T2["Tier 2"]
        UI["sp16-ui (std, forbid unsafe)"]
        AUDIO["sp16-audio (std, ClapHost + RT Engine)"]
    end
    subgraph T3["Tier 3"]
        RENDER["sp16-render (std, GLES2 Damage Renderer)"]
    end
    subgraph T4["Tier 4 (Leaf Binaries)"]
        APP["sp16-app (bin: sp16live, forbid unsafe)"]
        SIM["sp16-sim (bin: sp16-sim, forbid unsafe)"]
    end

    DSP --> CORE
    SEQ --> CORE
    MODEL --> CORE
    UI --> CORE
    UI --> MODEL
    AUDIO --> CORE
    AUDIO --> DSP
    AUDIO --> SEQ
    AUDIO --> HALSYS
    RENDER --> CORE
    RENDER --> UI
    APP --> CORE
    APP --> MODEL
    APP --> UI
    APP --> RENDER
    APP --> AUDIO
    APP --> HALSYS
    SIM --> CORE
    SIM --> SEQ
    SIM --> DSP
    SIM --> MODEL
    SIM --> UI
    SIM --> RENDER
    SIM --> AUDIO
```

**Cycle Check:** Every directed edge moves strictly downward in tier (`4 -> 3 -> 2 -> 1 -> 0`). Zero cycles possible by construction.

| # | Crate | Kind | `no_std` / `std` | Exact Crate Dependencies | `unsafe` Policy | Forbidden Imports / Invariants |
| :---: | :--- | :--- | :---: | :--- | :--- | :--- |
| **1** | `sp16-core` | lib | `#![no_std]` (0 heap) | *(none)* | `#![forbid(unsafe_code)]` | No `std`, no `alloc`, no I/O, no floats in ID/focus/PPQ logic; owns `MemoryBudget` atomic ceilings. |
| **2** | `sp16-hal-sys` | lib | `#![no_std]` | *(none; compiles `native/sp16-hal-612` C11 via `cc` crate in `build.rs`)* | `#![deny(unsafe_code)]`; `unsafe` solely in `src/ffi.rs` | No `sp16-core`/`sp16-model`; enforces `H-05`, `ERR-11`, `ERR-12`, `RED-09`, `CDC-SPI-32`, `ZERO-FLASH`, `INV-MS-BL`, `INV-MS-WDG`. |
| **3** | `sp16-dsp` | lib | `#![no_std]` (0 heap) | `sp16-core` *(links `libsp16_neon.a` via `build.rs`)* | `#![deny(unsafe_code)]`; `unsafe` solely in `src/neon_ffi.rs` | No `std`, no `alloc`, no syscalls, no locks, no logging. |
| **4** | `sp16-seq` | lib | `#![no_std]` (0 heap) | `sp16-core` | `#![forbid(unsafe_code)]` | No `std`, no `alloc`, no wall-clock calls (pure `i64` `960` PPQ). |
| **5** | `sp16-model` | lib | `std` | `sp16-core` | `#![forbid(unsafe_code)]` | Owns `Command`, `UndoLog`, `AppSnapshot`, `.sixteen` CBOR v2 `AtomicFs`, `.prj`/`.midnam`/`.zss` codecs. No `sp16-audio`, no `sp16-render`, no `sp16-hal-sys`, no raw pointers. |
| **6** | `sp16-ui` | lib | `std` | `sp16-core`, `sp16-model` | `#![forbid(unsafe_code)]` | Pure Elm/TEA: zero GL/EGL, zero ALSA, zero `std::fs`, zero `std::net`, zero `std::time::Instant::now()`. |
| **7** | `sp16-audio` | lib | `std` | `sp16-core`, `sp16-dsp`, `sp16-seq`, `sp16-hal-sys` | `#![deny(unsafe_code)]`; bounded `unsafe` in RT/CLAP FFI modules (`clap_abi`, `rack_cell`, `rt_ring`, `rt_audit`) | Links `sp16-hal-sys` for `spawn_rt_thread` affinity/mlock/syscalls; hardware audio I/O is injected via traits (`AudioIoSink`, `ClockSource`, `RtThreadHooks`). Owns `spawn_rt_thread`, `clack-host` + `ElfPreflight` + `ManuallyDrop` quarantine, `StreamRing`, `ForkJoin`. Zero `Mutex`/`RwLock`/alloc/log inside `process_block()`. |
| **8** | `sp16-render` | lib | `std` | `sp16-core`, `sp16-ui` | `#![forbid(unsafe_code)]` (safe Rust in `src/gles2.rs`) | Zero `sp16-model`, zero `sp16-audio`, zero backlight sysfs writes. |
| **9** | `sp16-app` | bin (`sp16live`) | `std` | `sp16-core`, `sp16-model`, `sp16-ui`, `sp16-render`, `sp16-audio`, `sp16-hal-sys` | `#![forbid(unsafe_code)]` | Never opens `/dev/watchdog`, `/sys/class/backlight/backlight*`, `/dev/mtd*`, `/dev/ubi*`, `/dev/mmcblk0*` directly; all HW (`path_guard`, `panel`, `dsf`, `crash_guard`, `storage_lease`, `ProDjLink`) passes through `sp16-hal-sys`. |
| **10** | `sp16-sim` | bin (`sp16-sim`) | `std` | `sp16-core`, `sp16-seq`, `sp16-dsp`, `sp16-model`, `sp16-ui`, `sp16-render`, `sp16-audio` | `#![forbid(unsafe_code)]` | Zero direct `sp16-hal-sys`/`sp16-app` deps. Headless software `sp16-sim` renders deterministic `800×480` PNG + `44.1 kHz` WAV + `w2g-v1-report.json` (no winit/glutin/cpal runtime crates). |

### 1.3 C11 Libraries & Workspace Governance (`clippy.toml` + `Cargo.toml`)
- **C11 Lib #1 (`libsp16_hal_612.a`, `native/sp16-hal-612/`):** Compiled via the `cc` crate inside `sp16-hal-sys/build.rs` (no CMake) with `-std=c11 -Wall -Wextra -Werror -pedantic -ffp-contract=off -fno-fast-math`; `armv7-unknown-linux-gnueabihf` adds `-mcpu=cortex-a9 -mfpu=neon -mfloat-abi=hard`. Sources: `native/sp16-hal-612/src/{sp16_hal_612.c, sp16_hal_hw_612.c}` with `include/sp16_hal_612.h`.
  - Single-core pinning wrapper in `sp16_hal_612.h`: `sp16_hal_status_t sp16_hal_rt_set_cpu_affinity(uint32_t cpu_index);` (keeping `sp16-app` `#![forbid(unsafe_code)]`).
- **C11 Lib #2 (`libsp16_neon.a`, `native/sp16-neon/`):** Compiled via `cc` crate in `sp16-dsp/build.rs`.
  - On `armv7-unknown-linux-gnueabihf`: **`-std=c11 -O3 -mfpu=neon -ffp-contract=off -fno-fast-math -march=armv7-a -mfloat-abi=hard -Wall -Wextra -Werror -pedantic`**.
  - On non-ARM hosts (`x86_64` / `aarch64`): **`-std=c11 -O2 -ffp-contract=off -fno-fast-math -Wall -Wextra -Werror -pedantic`** (portable scalar C11 reference path, avoiding nightly Rust `core::arch::arm` `#111800`!).
  - Exact exported C11 API (`~400 LOC` total across 4 `.c` files):
    - `void sp16_neon_set_fpscr_fz_dn(void);` (`vmrs`/`vmsr fpscr`, RMW `fpscr |= 0x03000000u` — bit 24 `FZ` + bit 25 `DN`, preserving NZCV/rounding flags!)
    - `void sp16_neon_scrub_nonfinite_f32(float *buf, size_t n);` (`0x7F80_0000` mask NaN/Inf/subnormal scrubber before `vmaxq`/`vminq`)
    - `float sp16_neon_peak_abs_f32(const float *buf, size_t n);`
    - `void sp16_neon_mix_add_gain_f32(float *dst, const float *src, float gain, size_t n);`
    - `void sp16_neon_mix_fade_stereo_f32(float *dst_l, float *dst_r, const float *src_l, const float *src_r, float g0, float g1, size_t n);`
    - `void sp16_neon_soft_clip_f32(float *buf, float drive, size_t n);`
    - `void sp16_neon_biquad_block_f32(float *buf, float *z1, float *z2, const float coeff[5], size_t n);`
    - `void sp16_neon_dsf_condition_f32(float *send_l, float *send_r, float *ret_l, float *ret_r, size_t n);` (`sendGain=0.5f`, `returnGain=-2.1672f` combining `180°` invert)
    - `void sp16_neon_resample_hermite_f32(float *dst, const float *src, size_t src_len, double *phase, double ratio, size_t n);`
    - `size_t sp16_neon_resample_sinc16_block_f32(const float *src, size_t src_len, float *dst, size_t dst_len, double start_pos, double ratio, double *out_end_pos);` (16-tap Kaiser-windowed `Sinc16` polyphase resampler in `native/sp16-neon/src/sp16_neon_resample.c`)
- **Workspace `clippy.toml` & `[workspace.lints]`:**
  - `warnings = "deny"`, `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, `todo = "deny"`, `unimplemented = "deny"`, `dbg_macro = "deny"`, `print_stdout = "deny"`, `print_stderr = "deny"` (allowed only in `sp16-sim` CLI reporting).
  - `disallowed-methods` blocks `std::fs::File::create` outside `sp16-model` atomic writer (`B.commit`), blocks `libc::mlockall` outside `sp16-hal-sys`, blocks `std::thread::spawn` / `pthread_create` inside audio/dsp crates (must use `spawn_rt_thread()`), and blocks `std::thread::sleep` inside `sp16-audio`/`sp16-dsp`/`sp16-seq`.
  - `[profile.release]`: `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`.
- **RT Zero-Allocation Tripwire (`#[cfg(feature = "rt-audit")]`):** Custom `#[global_allocator]` installed in `sp16-audio` test harnesses and `rt-audit` CI builds tracks a thread-local `IN_RT_TICK` flag; any heap alloc/realloc/free during a Core 3 block increments an atomic violation counter and panics/fails the gate.

---

## 2. Core Rust Type Contracts (`sp16-core`, `sp16-model`, `sp16-ui`)

### 2.1 Range-Checked ID Newtypes (`sp16-core/src/ids.rs`)
```rust
#![no_std]

pub const RACK_COUNT: usize = 16;
pub const TRACK_COUNT: usize = 16;
pub const PATTERN_COUNT: usize = 16;
pub const FX_SLOT_COUNT: usize = 4;
pub const SEND_BUS_COUNT: usize = 4;
pub const STEP_COUNT: usize = 64;
pub const PPQ_PER_QUARTER: i64 = 960;

macro_rules! define_bounded_id {
    ($name:ident, $max:expr) => {
        #[repr(transparent)]
        #[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default)]
        pub struct $name(u8);

        impl $name {
            pub const MAX: u8 = $max;
            pub const COUNT: usize = ($max as usize) + 1;

            #[inline]
            pub const fn new(raw: u8) -> Option<Self> {
                if raw <= Self::MAX { Some(Self(raw)) } else { None }
            }

            #[inline]
            pub const fn from_const(raw: u8) -> Self {
                assert!(raw <= Self::MAX, "ID out of range at compile time");
                Self(raw)
            }

            #[inline]
            pub const fn get(self) -> u8 { self.0 }

            #[inline]
            pub const fn index(self) -> usize { self.0 as usize }
        }
    };
}

define_bounded_id!(RackId, 15);
define_bounded_id!(TrackId, 15);
define_bounded_id!(PatternId, 15);
define_bounded_id!(FxSlotId, 3);
define_bounded_id!(SendBusId, 3);
define_bounded_id!(StepIdx, 63);
```

### 2.2 `FocusContext` & Exact 32-Bit Packed `RtFocusWord(AtomicU32)` (`sp16-core/src/focus.rs`)

Exact bit allocation (`4 + 4 + 3 + 2 + 1 + 1 + 17 = 32` bits, zero gaps, zero overlap):

| Bits | Width | Hex Mask | Shift | Field | Valid Values |
| :---: | :---: | :--- | :---: | :--- | :--- |
| `[3:0]` | `4` | `0x0000_000F` | `0` | `focused_rack` | `0..=15` (`RackId`) |
| `[7:4]` | `4` | `0x0000_00F0` | `4` | `selected_track` | `0..=15` (`TrackId`) |
| `[10:8]` | `3` | `0x0000_0700` | `8` | `pad_mode` | `0..=7` (`PadMode`) |
| `[12:11]` | `2` | `0x0000_1800` | `11` | `rack_layer` | `0..=3` (`RackLayer`) |
| `[13]` | `1` | `0x0000_2000` | `13` | `pads_captured` | `0 \| 1` (`bool`) |
| `[14]` | `1` | `0x0000_4000` | `14` | `pads_silent` | `0 \| 1` (`bool`) |
| `[31:15]` | `17` | `0xFFFF_8000` | `15` | `epoch` | `0..=131_071` (wrapping generation) |

```rust
use core::sync::atomic::{AtomicU32, Ordering};
use crate::ids::{FxSlotId, PatternId, RackId, SendBusId, TrackId};

pub const RACK_MASK: u32         = 0x0000_000F;
pub const TRACK_MASK: u32        = 0x0000_00F0;
pub const PAD_MODE_MASK: u32     = 0x0000_0700;
pub const RACK_LAYER_MASK: u32   = 0x0000_1800;
pub const PADS_CAPTURED_BIT: u32 = 0x0000_2000;
pub const PADS_SILENT_BIT: u32   = 0x0000_4000;
pub const EPOCH_MASK: u32        = 0xFFFF_8000;
pub const EPOCH_SHIFT: u32       = 15;
pub const EPOCH_MAX: u32         = 0x0001_FFFF;

const _: () = {
    let union = RACK_MASK | TRACK_MASK | PAD_MODE_MASK | RACK_LAYER_MASK
        | PADS_CAPTURED_BIT | PADS_SILENT_BIT | EPOCH_MASK;
    assert!(union == u32::MAX, "RtFocusWord must cover all 32 bits");
    assert!((RACK_MASK & TRACK_MASK) == 0);
    assert!(((RACK_MASK | TRACK_MASK) & PAD_MODE_MASK) == 0);
    assert!(((RACK_MASK | TRACK_MASK | PAD_MODE_MASK) & RACK_LAYER_MASK) == 0);
    assert!(((RACK_MASK | TRACK_MASK | PAD_MODE_MASK | RACK_LAYER_MASK) & PADS_CAPTURED_BIT) == 0);
    assert!(((0x0000_3FFF) & PADS_SILENT_BIT) == 0);
    assert!((0x0000_7FFF & EPOCH_MASK) == 0);
};

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PadMode {
    #[default]
    TrackTrigger = 0,
    Mute         = 1,
    Chromatic    = 2,
    Slice        = 3,
    StepSelect   = 4,
    Scene        = 5,
    Pattern      = 6,
    RackSelect   = 7,
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum RackLayer {
    #[default]
    Sample = 0,
    Synth  = 1,
    Fx     = 2,
    Mod    = 3,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct FocusContext {
    pub focused_rack: RackId,
    pub selected_track: TrackId,
    pub selected_pattern: PatternId,
    pub selected_fx_slot: FxSlotTarget,
    pub pad_mode: PadMode,
    pub rack_layer: RackLayer,
    pub pads_captured: bool,
    pub pads_silent: bool,
    pub epoch: u32,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct RtFocusSnapshot {
    pub focused_rack: RackId,
    pub selected_track: TrackId,
    pub pad_mode: PadMode,
    pub rack_layer: RackLayer,
    pub pads_captured: bool,
    pub pads_silent: bool,
    pub epoch: u32,
}

#[repr(align(64))]
pub struct RtFocusWord(AtomicU32);

impl RtFocusWord {
    pub const fn new(initial_packed: u32) -> Self { Self(AtomicU32::new(initial_packed)) }
    #[inline]
    pub fn store(&self, ctx: &FocusContext) { self.0.store(ctx.pack_rt(), Ordering::Release); }
    #[inline]
    pub fn load(&self) -> RtFocusSnapshot { RtFocusSnapshot::unpack(self.0.load(Ordering::Acquire)) }
}
```
(`FocusContext::pack_rt()` masks `epoch & EPOCH_MAX` and shifts left `15`; `RtFocusSnapshot::unpack()` maps all 3-bit and 2-bit enums totally — zero panics, zero UB.)

### 2.3 Targets, Compile-Time Verified `GestureRule`, `SurfaceAction` & `LampFrame` (`sp16-core/src/surface.rs`)
```rust
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum FxSlotTarget {
    Track { rack: RackId, track: TrackId, slot: FxSlotId },
    RackBus { rack: RackId, slot: FxSlotId },
    SendBus { bus: SendBusId, slot: FxSlotId },
    Master { slot: FxSlotId },
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum SoundTarget {
    Track { rack: RackId, track: TrackId },
    RackBus { rack: RackId },
    SendBus { bus: SendBusId },
    Master,
}

pub mod modifier {
    pub const NONE: u16      = 0;
    pub const SHIFT: u16     = 1 << 0;
    pub const SCALE: u16     = 1 << 1;
    pub const FUNC: u16      = 1 << 2;
    pub const COPY: u16      = 1 << 3;
    pub const DELETE: u16    = 1 << 4;
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ControlId {
    Pad(u8), StepBtn(u8), Encoder(u8),
    TransportPlay, TransportStop, TransportRec,
    RackPrev, RackNext, ModeBtn(PadMode),
    UndoBtn, RedoBtn, SaveBtn, StripTouch, PowerKey,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum GestureTrigger {
    Tap, DoubleTap, LongPressMs(u16), EncoderTurn, StripSlide, HoldRelease,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ScreenId {
    Home, Mixer, Sequencer, SampleEdit, SynthEdit, FxChain, ModMatrix, FileBrowser, Settings, Calibration,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SurfaceAction {
    TriggerPad { index: u8, velocity: u8 },
    ToggleStep { step: StepIdx },
    SelectTrack { track: TrackId },
    SetRack { rack: RackId },
    SetPadMode(PadMode),
    SetRackLayer(RackLayer),
    AdjustParam { target: SoundTarget, param_id: u16, delta: i16 },
    ToggleMute(SoundTarget),
    ToggleSolo(SoundTarget),
    TransportToggle,
    TransportStop,
    RecordArmToggle,
    Undo,
    Redo,
    SaveProject,
    StripModulate { pos: u8, two_finger: bool },
    OpenScreen(ScreenId),
    RequestStandby,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct GestureRule {
    pub control: ControlId,
    pub trigger: GestureTrigger,
    pub modifier_mask: u16,
    pub required_mode: Option<PadMode>,
    pub action: SurfaceAction,
    pub priority: u8,
}

pub const GESTURE_RULES: &[GestureRule] = &[
    GestureRule { control: ControlId::TransportPlay, trigger: GestureTrigger::Tap, modifier_mask: modifier::NONE, required_mode: None, action: SurfaceAction::TransportToggle, priority: 10 },
    GestureRule { control: ControlId::TransportStop, trigger: GestureTrigger::Tap, modifier_mask: modifier::NONE, required_mode: None, action: SurfaceAction::TransportStop, priority: 10 },
    GestureRule { control: ControlId::UndoBtn, trigger: GestureTrigger::Tap, modifier_mask: modifier::NONE, required_mode: None, action: SurfaceAction::Undo, priority: 20 },
    GestureRule { control: ControlId::UndoBtn, trigger: GestureTrigger::Tap, modifier_mask: modifier::SHIFT, required_mode: None, action: SurfaceAction::Redo, priority: 25 },
    GestureRule { control: ControlId::PowerKey, trigger: GestureTrigger::LongPressMs(1500), modifier_mask: modifier::NONE, required_mode: None, action: SurfaceAction::RequestStandby, priority: 100 },
    // Full 16-pad, 16-step, 6-encoder, strip, and mode rules populated identically in M1/M2.
];

const fn validate_gesture_rules(rules: &[GestureRule]) {
    let mut i = 0;
    while i < rules.len() {
        assert!(rules[i].modifier_mask.count_ones() <= 1, "GestureRule must allow <= 1 modifier bit");
        i += 1;
    }
}
const _: () = validate_gesture_rules(GESTURE_RULES);

pub const SPI_LED_RGB_MAX: u8 = 74;   // 0x4A hardware clamp (TX[1..96])
pub const SPI_DIMMER_MIN: u8  = 1;
pub const SPI_DIMMER_MAX: u8  = 4;

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct LampFrame {
    pub pads_rgb: [[u8; 3]; 16],   // TX[1..=48]  (16 RGB pad LEDs)
    pub step_rgb: [[u8; 3]; 16],   // TX[49..=96] (16 RGB step LEDs; 32 total verified on silicon)
    pub button_leds: u16,          // Mapped to button LED TX bytes inside sp16-hal
    pub dimmer: u8,                // TX[110] clamped 1..=4
    pub hard_mute: bool,           // TX[102] bit 0
    pub standby_req: bool,         // TX[103] bit 0 (set ONLY by standby FSM)
}

impl LampFrame {
    pub fn clamp_in_place(&mut self) {
        for rgb in self.pads_rgb.iter_mut().chain(self.step_rgb.iter_mut()) {
            rgb[0] = rgb[0].min(SPI_LED_RGB_MAX);
            rgb[1] = rgb[1].min(SPI_LED_RGB_MAX);
            rgb[2] = rgb[2].min(SPI_LED_RGB_MAX);
        }
        self.dimmer = self.dimmer.clamp(SPI_DIMMER_MIN, SPI_DIMMER_MAX);
    }
}
```

### 2.4 `Command`, Transactional `UndoLog`, `AppSnapshot` & Pure Elm/TEA `view()` (`sp16-model`, `sp16-ui`)
```rust
// sp16-model/src/command.rs — Zero raw pointers, zero closures, total value objects.
#[derive(Clone, PartialEq, Debug)]
pub enum Command {
    SetParam { target: SoundTarget, param_id: u16, value: f32 },
    SetStepTrig { rack: RackId, track: TrackId, pattern: PatternId, step: StepIdx, state: StepState },
    SetRoute { rack: RackId, track: TrackId, dst: RouteDst, gain: f32, mute: bool },
    SetModSlot { rack: RackId, track: TrackId, slot: u8, value: ModSlot },
    SetFxBypass { target: FxSlotTarget, bypassed: bool },
    SetFxParam { target: FxSlotTarget, param_id: u16, value: f32 },
    SetPatternLength { rack: RackId, track: TrackId, pattern: PatternId, len_steps: u8 },
    LoadSample { rack: RackId, track: TrackId, sample_id: SampleAssetId },
    SetFocus(FocusContext),
    SetBpm(f32),
    SetSwing(f32),
    Batch { label_id: u16, ops: Vec<Command> },
}

// sp16-model/src/undo.rs — Transactional inverse-op log (bounded 256 groups & 64 MiB MemoryBudget, zero raw pointers).
#[derive(Clone, PartialEq, Debug)]
pub enum ReversibleOp {
    Param { target: SoundTarget, param_id: u16, before: f32, after: f32 },
    StepTrig { rack: RackId, track: TrackId, pattern: PatternId, step: StepIdx, before: StepState, after: StepState },
    Route { rack: RackId, track: TrackId, before: RouteState, after: RouteState },
    ModSlot { rack: RackId, track: TrackId, slot: u8, before: ModSlot, after: ModSlot },
    FxBypass { target: FxSlotTarget, before: bool, after: bool },
    FxParam { target: FxSlotTarget, param_id: u16, before: f32, after: f32 },
    PatternLen { rack: RackId, track: TrackId, pattern: PatternId, before: u8, after: u8 },
    Focus { before: FocusContext, after: FocusContext },
    Bpm { before: f32, after: f32 },
    Swing { before: f32, after: f32 },
}

#[derive(Clone, Debug)]
pub struct UndoGroup {
    pub tx_id: u64,
    pub label_id: u16,
    pub ops: Vec<ReversibleOp>,
}

pub struct UndoLog {
    past: std::collections::VecDeque<UndoGroup>,
    future: Vec<UndoGroup>,
    active_tx: Option<UndoGroup>,
    max_groups: usize, // Locked default: 256 (plus 64 MiB MemoryBudget eviction)
    next_tx_id: u64,
}
// API: begin_tx(label_id) -> u64, record(op), commit_tx() -> Result<u64, UndoError>,
//      rollback_tx(&mut AppModel), undo(&mut AppModel) -> Result<Option<Vec<RtCmd>>, UndoError>,
//      redo(&mut AppModel) -> Result<Option<Vec<RtCmd>>, UndoError>.

// sp16-model/src/snapshot.rs — Cheap Arc-shared immutable projection.
#[derive(Clone, Debug)]
pub struct AppSnapshot {
    pub revision: u64,
    pub focus: FocusContext,
    pub transport: TransportSnapshot,
    pub racks: std::sync::Arc<[RackSnapshot; 16]>,
    pub send_buses: std::sync::Arc<[BusSnapshot; 4]>,
    pub master: BusSnapshot,
    pub meters: MeterSnapshot,
    pub active_screen: ScreenId,
    pub modal: Option<ModalSnapshot>,
    pub undo_depth: u16,
    pub redo_depth: u16,
    pub sys_health: SysHealthSnapshot,
}

// sp16-ui/src/lib.rs — Pure Elm/TEA view contract (zero GL, zero ALSA, zero I/O).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct RectI16 { pub x: i16, pub y: i16, pub w: u16, pub h: u16 } // Clamped to 800x480

#[derive(Clone, Debug)]
pub struct RenderPlan {
    pub frame_revision: u64,
    pub full_redraw: bool,
    pub dirty_rects: Vec<RectI16>,
    pub commands: Vec<DrawCmd>,
    pub lamp_frame: LampFrame,
}

pub fn update(model: &mut AppModel, msg: UiMsg) -> UiEffects;
pub fn view(snap: &AppSnapshot) -> RenderPlan;
```

- **Canonical Project Persistence Format (Single SSOT — Zero Alternative Formats):**
  - **`.sixteen` CBOR v2** directory bundle (`<name>.sixteen/`):
    - `manifest.cbor` (`schema_version: 2`, UUID, chunk CRC-32C Castagnoli table, SHA-256 tree)
    - `project.cbor` (Global settings, Sends, Master, AFS owner, Arrangement, active focus)
    - `scene-01.cbor .. scene-16.cbor` (**sole** canonical per-Rack chunk filenames — `rack-*.cbor` banned and rejected with `SchemaConflict`)
    - `samples/` (content-addressed `.wav` assets), `plugins/` (opaque CLAP state blobs), `source/` (provenance metadata)
  - Committed atomically on FAT32 via **`6`-phase `B.commit` WAL** (`PRE_RECOVER -> STAGING -> SEAL -> MOVE_OLD -> INSTALL -> CLEAN -> COMMITTED`) with `fsync(file_fd) + fsync(dir_fd)`, pre-read `recover()` before `carry_over()`, rename-only `B.orphan-*` preservation, and `>= 256 MiB` eMMC free-space floor.

---

## 3. RT Audio Threading, 4-Core Cortex-A9 Pinning & Native 2D Engine

### 3.1 Exact 4-Core Pinning Matrix (`i.MX6Quad`, `996 MHz`)

| Core | Policy / Kernel Args | Threads & IRQs Pinned | Responsibility |
| :---: | :--- | :--- | :--- |
| **Core 0** | `SCHED_OTHER` (nice `0`) | `main-ui-store`, `background-io`, `net-pdjl` | Elm/TEA `update()`/`view()`, `Store` + `UndoLog`, atomic FAT32 `.sixteen` CBOR v2 I/O, `sp16-render` GLES2 (`etnaviv` DRM/GBM/EGL @ `59.5 Hz` vsync), Pro DJ Link `UDP 50000–50002`, background thermal/RSS monitor. |
| **Core 1** | `SCHED_OTHER` / `SCHED_FIFO` + `sp16-audio-irqs` | `20ec000.dma-controller` (SDMA), `2028000/202c000/2030000.ssi` IRQs; `fork-join-w0` (`SCHED_FIFO 80`); `disk-streamer` (`SCHED_FIFO 45`); `clap-main-worker` (`SCHED_OTHER`) | Dedicated Audio IRQs, lazy-waking `ForkJoin` DSP helper (wakes **only** when `eligible_tracks >= 4 && active_voices > 0`), consumer-acked `StreamRing` disk I/O + preview, non-RT `.clap` lifecycle (`init`/`activate`/`state`/`GUI`). |
| **Core 2** | `SCHED_FIFO 50..90` | `panel-spi` (`SCHED_FIFO 90` w/ mandatory bounded `3 ms` sleep), `midi-io` (`SCHED_FIFO 75`), `strip-spi` (`SCHED_FIFO 70`), `dac7811-slew` (`SCHED_FIFO 50`) | ECSPI1 `3 ms` Panel SPI (`XREADY2` + `SPI_CS_WORD` + PIO, `DSX1128` touch, `POWER` key), `AD7147` Touch Strip `3 ms`, DIN + USB-B `S1R72V27` RawMIDI, `DAC7811` `50 ms` slew. |
| **Core 3** | `nohz_full=3 rcu_nocbs=3` isolated, `SCHED_FIFO 95`, `>= 1 MiB` stack | `audio-rt` **ONLY** | Exclusive RT audio callback (`64` frames @ `44.1 kHz` = `1,451.25 µs`), `mlockall(MCL_CURRENT)`, `sp16_neon_set_fpscr_fz_dn()` (`0x0300_0000`), `sp16-neon` DSP, zero heap, zero locks, zero logs, `<= 7` syscalls/block (`<= 1` `clock_gettime` + `<= 6` raw ALSA ioctls/block). |

> **Measured Kernel Engineering Notes (`newkernel` Silicon Field Notes):**
> 1. **`NO_HZ_FULL` vs `NO_HZ_IDLE`:** `NO_HZ_FULL` enables context tracking on every syscall across all cores (null syscall: `1,837 ns` on Core 3 / `753 ns` others vs `467–470 ns` under `NO_HZ_IDLE`). Keeping `audio-rt` at **`<= 7` syscalls/block** caps context-tracking cost under `< 14 µs` (`< 1%` of `1,451.25 µs`) in both modes.
> 2. **Panel SPI on Core 2 w/ Bounded Sleep:** Stock ran panel SPI on Core 0 (`FIFO 98`); v3 pins `panel-spi` on Core 2 (`FIFO 90`) with mandatory bounded `3 ms` sleep + `XREADY2` gate so UI/GLES2 on Core 0 and `sp16-wdog` (`FIFO 99`) never starve. M1 HIL certifies `0` all-`00` blocks and `<= 1` bad CRC per `10,000` frames.
> 3. **Audio SDMA IRQ Placement:** Pinning audio IRQs to Core 1 via `sp16-audio-irqs` leaves Core 3 `100%` IRQ-free for `audio-rt`.
> 4. **Multi-Core Lazy Wake:** Waking helper threads unconditionally on idle blocks degraded audio CPU by `~20–35 µs/block`. `fork-join-w0` sleeps on a futex until a block strictly crosses `FORK_THRESHOLD = 4` active tracks.

### 3.2 Native 2D `[[T; 16]; 16]` Engine Architecture & Fixed Memory Budget
```mermaid
flowchart LR
    CORE0["Core 0: Store + UI + Net"] -- "RtFocusWord (AtomicU32) + RtCmdRing (SPSC)" --> CORE3
    CORE2["Core 2: Panel / Strip / MIDI / DAC7811"] -- "MidiEventRing (SPSC)" --> CORE3
    CORE1["Core 1: DiskStreamer + ClapWorker"] -- "StreamRing (Consumer-Acked SPSC)" --> CORE3
    CORE3["Core 3: audio-rt (64f @ 44.1kHz)"] -- "Triple-Buffered MeterSnapshot + RtEventRing" --> CORE0
    CORE3 -- "ForkJoin Futex (only if >=4 active tracks)" --> W0["Core 1: fork-join-w0"]
    W0 --> CORE3
    CORE3 -- "Triple-SSI S16 TDM256 / S24_LE" --> ALSA["hw:ak4458audio,0 + hw:ak4452audio,0/,1"]
```

| Engine Subsystem | Canonical Data Layout | Hot RAM Footprint | Key Contract |
| :--- | :--- | :---: | :--- |
| **Sequencer** | `[[TrackSeqState; 16]; 16]` + cold bank `[16][16][16][64]` `StepEvent` (`16 B`) | `8 KiB` hot (`4.0 MiB` cold) | Independent `pattern_start_ppq: i64` (`960` PPQ) per `(rack, track)` cell; quantized switch on step/beat/bar boundary; micro-timing, probability, ratchet, P-locks. |
| **2D Mixer / OutputRouter** | `[[OutputRoute; 16]; 16]` (`24 B`/cell) | `6 KiB` | Routes any `(rack, track)` to `Master \| RackBus(r) \| SendBus(0..3) \| Cue \| DirectOut(0..3)` with per-route **`SelectorFade`** (`64`-sample clickless equal-power crossfade state machine on route switch/mute). |
| **2D ModMatrix** | `[[[ModSlot; 16]; 16]; 16]` (`16 B`/slot) + `[[u16; 16]; 16]` `active_mask` | `64.5 KiB` | Iterates strictly via `mask.trailing_zeros()` — zero CPU spent on unassigned slots. |
| **FX-Owned Tail / Sleep** | `FxProcessor::process_block(&mut self, buf: &mut Block64Stereo, sr: u32) -> TailState` | `128 KiB` pool (+ bounded `64 MiB` `DevicePool` ceiling) | Returns `Active \| TailRemaining(u32) \| Sleeping`. When input peak `< -96 dBFS` and `TailRemaining == 0`, skips DSP math completely (eliminates `360 µs/block` idle heating defect). |
| **`ForkJoin` Pool** | `const MAX_WORKERS: usize = 3` (`1` active on SP-16 Core 1) | `4 KiB` | Lazy futex wake **only** when `eligible_tracks >= 4 && active_voices > 0`; bounded `100 µs` join spin fallback to inline Core 3 execution if Core 1 is preempted. |
| **Consumer-Acked `StreamRing`** | `16` concurrent slots × `4,096` stereo `f32` frames (`32 KiB`/slot) | `512 KiB` | Separate `write_pos`, `read_pos`, and `read_ack` (`AtomicU32`). Core 1 NEVER overwrites frames until Core 3 finishes the `64`-frame read slice and advances `read_ack`. |
| **Scratch / Bus Buffers** | `16` rack + `4` send + `1` master + `1` cue + `4` direct + `1` scratch `Block64Stereo` (`#[repr(C, align(16))]`) | `13.5 KiB` | Total RT hot-loop working set: **`~92 KiB`** (well inside `1 MiB` `PL310` L2 cache!). Global `1 GiB` `MemoryBudget`: `832 MiB` App (`448` Sample + `128` CLAP + `64` Undo + `64` FX + `64` Import + `32` UI + `32` Core) + `192 MiB` OS. |

- **Audio Period Geometry:** `64`-frame DSP blocks @ `44,100 Hz` (`1,451.25 µs` budget). `ak4458audio,0`: `period=64, periods=2` (`128`-frame buffer); `ak4452audio,0` & `,1`: `period=64, periods=4` (`256`-frame buffer), with `64|128|256` user-selectable headroom in Utility.

---

## 4. Rendering & Desktop Simulator Architecture (`sp16-render` + `sp16-sim`)

### 4.1 Native `800×480` Damage-Tracked GLES 2.0 Renderer (`sp16-render`)
- **Single Draw Pipeline:** Two GLES 2.0 shaders total — (1) solid/SDF rounded-rect & meter shader, (2) textured bitmap/SDF glyph atlas & waveform polyline shader.
- **Triple-Buffered Streaming VBO Ring (`3 × 128 KiB`):** Eliminates `etnaviv` GC2000 GPU-read buffer reuse stalls (measured `5.1 ms -> 1.4 ms/frame`).
- **Damage-Tracked Partial Swaps:** Consumes `RenderPlan::dirty_rects` (`RectI16` merged/coalesced, max `16` rects/frame), sets `glScissor` per rect, and calls **`eglSwapBuffersWithDamageKHR`** on SP-16 Mesa `etnaviv`/`kmsro` (cutting GL time from `1.4 -> 0.96 ms/frame` and DDR traffic from `398/146 -> ~300/72 MB/s`), with deterministic full-swap fallback when the desktop GL context lacks `EGL_KHR_swap_buffers_with_damage`.
- **Two Compile-Time Platform Adapters:**
  1. `backend-drm` (SP-16 `armv7-unknown-linux-gnueabihf`): `/dev/dri/card0` (`imx-drm` LVDS `800×480` `CWX4352`) + `/dev/dri/renderD128` (`etnaviv` GBM/EGL/GLES 2.0). Backlight remains outside `sp16-render` (owned by `sp16-app` -> `sp16-hal-sys` -> `pwm-backlight.1`).
  2. `backend-gl` (optional desktop GLES2 preview): Binds GL loader function pointers supplied by the host GL context; headless `sp16-sim` uses the deterministic software rasterizer (PNG + WAV) with no GUI/audio runtime crates.

### 4.2 Headless Software Simulator & Wire-to-Glass E2E Harness (`sp16-sim`)
- Runs headless on Linux (`x86_64-unknown-linux-gnu`) with zero external GUI/audio crates: the deterministic software rasterizer in `sp16-render` renders exact `800×480` framebuffers and writes PNG captures, while `sp16-audio` renders deterministic `44.1 kHz` WAV artifacts and `w2g-v1-report.json`. `sp16-render` is `#![forbid(unsafe_code)]`; its GLES2 compiler lives in the safe `src/gles2.rs`.
- Headless CLI: `sp16-sim --headless-smoke [--out-dir <dir>] [--wf all|m0|m1|m2|m3] [--soak-blocks <N>]` covering `WF-01..WF-22` (`22` workflows, required `800×480` PNGs and WAVs, plus `--render-parity-suite <out_dir>`).
- Asserts both **audio output** (RMS/peak/click-free bounds on rendered `.wav`) and **visual output** (deterministic software PNG pixels / perceptual pixel-diff vs golden snapshots) with zero direct `sp16-hal-sys` or `sp16-app` linkage.

---

## 5. Exact Vertical Playable Roadmap (`M0 -> M1 -> M2 -> M3`)

### 5.1 Build Root & Universal Gate Rules (Out-of-Tree + `ulimit -c 0`)
- **Zero builds inside `/` on Windows `C:\` (`/mnt/c/...`).** All compilation, sandboxes, and QEMU runs execute out-of-tree on Linux ext4:
  - `export CARGO_TARGET_DIR="$HOME/builds/sp16live"`
  - `export SP16_HAL_BUILD_DIR="$HOME/builds/sp16-hal"`
  - `ulimit -c 0` before every test, QEMU, fuzz, or mutation invocation.
- **Core Universal Gates:**
  1. `cargo clippy --workspace --all-targets -- -D warnings`
  2. `cargo check -p sp16-core -p sp16-seq -p sp16-dsp --no-default-features`
  3. `cargo test --workspace` (with `rt-audit` allocator tripwire active on `sp16-audio`)
  4. `cargo test -p sp16-hal-sys` (compiles `native/sp16-hal-612` C11 via the `cc` crate in `sp16-hal-sys/build.rs`; no CMake step).
  5. Cross-compile (`armv7-unknown-linux-gnueabihf`): `cargo build --release --target armv7-unknown-linux-gnueabihf -p sp16-app` (which builds the C11 HAL via `cc` in `sp16-hal-sys/build.rs`) + `readelf -h -d -V` verifying `ELF32`, `ARM EABI5`, hard-float `Tag_ABI_VFP_args`, `GLIBC <= 2.36`, and closed `DT_NEEDED` inside `apps/sp16live/lib/` (`<= 16 MiB`).
  6. `sp16-neon` scalar-vs-NEON differential test under `qemu-arm` (`max_abs_err <= 1e-6`, `FPSCR.FZ|DN == 0x0300_0000` verified, bit-exact NaN/Inf/subnormal clamp).
  7. `cargo audit --deny warnings` + `cargo deny check advisories bans licenses sources` (`AGPL-3.0-only` compatible) + `INV-FW-03` clean-room scan.
  8. L4 Mutation Testing (`cargo-mutants` inside disposable `$HOME/builds/sandboxes/sp16live-mut`, `ulimit -c 0`, **`100%` killed** on `sp16-core` invariants, `sp16-seq` `pattern_start_ppq`, and `sp16-model` `UndoLog` + `AtomicFs`).

### 5.2 Milestone & Wave Breakdown

| Milestone | Waves | Concrete Deliverables | Exit Gate (Pass Criteria) |
| :--- | :---: | :--- | :--- |
| **M0 — Foundation, `BOOT-CONTRACT v0.2` Bundle & Silent Vertical Slice** | **W0–W2** | • W0: Scaffold `/` workspace (`10` crates + `native/sp16-neon` + `native/sp16-hal-612`), `clippy.toml`, `rust-toolchain.toml`, CI workflow.<br>• W1: Implement `sp16-hal-612` C11 HAL via `cc` in `sp16-hal-sys/build.rs` + `sp16_hal_rt_set_cpu_affinity()`; build `sp16-core` complete contracts (`MemoryBudget`, `RtFocusWord`, `GestureRule`) + `sp16-hal-sys`.<br>• W2: `sp16-ui` Persistent `52/364/64` Chrome + `DSX1128` 5-point Touch Cal + `sp16-render` damage-tracked GLES2 (`backend-drm` + `backend-gl`) + headless software PNG+WAV `sp16-sim` + `apps/sp16live/` Bookworm `armhf` bundler (`alsa.conf`, `launch.sh`, `app.ini`, `SHA256SUMS.txt`). | Gates 1–5 + 7 green; `WF-01..WF-03` pass; physical SP-16 boots `apps/sp16live/` via `newkernel` `6.12`, renders `59.5 Hz` GLES2 Home screen via `etnaviv`, resets `k612.boots=0`, exits cleanly via `/run/sp16-next`. |
| **M1 — Playable RT Audio, Core `16×16` MVP & Panel SPI** | **W3–W5** | • W3: `native/sp16-neon` (`~400` LOC C11 ARMv7 NEON + scalar ref) + `sp16-dsp` (SVF/biquad, sampler/Hermite resampler, `SelectorFade`, Prophet-6 DSF conditioning, FX-owned tail/sleep trait, stock FX).<br>• W4: `sp16-seq` `[[TrackSeqState; 16]; 16]` (`pattern_start_ppq`, `960` PPQ, 64-step polymeter, 3-scope Pattern Launch, Arm Mute Latch) + `sp16-audio` Core 3 loop, `StreamRing` consumer-acked pool, `rt-audit` alloc tripwire.<br>• W5: Wire Core 2 `panel-spi` (`XREADY2` + `SPI_CS_WORD` + PIO, `DSX1128`, `POWER` key, `LampFrame`), `strip-spi` (`AD7147`), `dac7811-slew`, Core 1 `sp16-audio-irqs` + `disk-streamer`, Triple-SSI ALSA (`RED-09`), Home/Track View (`3` FX slots)/`FxPickerSheet`/`SampleBrowser`/Mixer/Sequencer, and `.sixteen` CBOR v2 `AtomicFs` (`B.commit` WAL). | Gates 1–7 green; `WF-04..WF-12` pass; physical SP-16 plays pads + `16×16` multi-rack patterns through `ak4458audio`/`ak4452audio` (`0` xruns in `300 s` @ `64×2`, `0` all-`00` SPI blocks, `<= 1` bad CRC / `10,000` frames, `0` RT heap allocs); power-cut WAL tests pass. |
| **M2 — Studio DSP, `armhf` CLAP, Arranger, Sampling & v1 Migration** | **W6–W8** | • W6: Studio DSP suite (EQ+FFT, Comp+Sidechain DAG cycle guard, MultiDelay, MultiReverb, Saturator) + full 2D Mixer/OutputRouter + 2D ModMatrix + Core 1 `ForkJoin` lazy-wake worker.<br>• W7: Complete `sp16-model` `Command`, transactional `UndoLog` (`256` groups, `64 MiB` cap), `SHIFT+SelectorPush` Context Action Sheet, Arranger visual `4×4` Rack Mask, Live Sampling/Wave Edit, and read-only `.sixteen` v1 migration import.<br>• W8: `clack-host` (`armhf` sealed-`memfd` + `sp16-clap-probe` + `ManuallyDrop` quarantine + inline CLAP Instruments/FX), DIN MIDI (`serdev`) + USB-B `S1R72V27` RawMIDI (`31,250` baud, `50 ms` stale drop), Pro DJ Link `UDP 50000–50002` (`IP_MULTICAST_IF=eth0`). | Gates 1–8 green including `WF-13..WF-17`, `sp16-sim --headless` Wire-to-Glass E2E (WAV + PNG golden diffs), `UndoLog` rollback fuzzing, sudden power-cut fault injection on FAT32 `B.commit`, ASan/TSan/Miri, and **100% L4 mutation score**. |
| **M3 — Pioneer `.prj` Interop & Stage Certification** | **W9–W11** | • W9: Bidirectional Pioneer `.prj` import (`LaunchMode::Exclusive` preserved) and export with compatibility report + `USB STOP` safe unmount (`StorageLease`).<br>• W10: Prophet-6 analog calibration wizard (`0.5f`/`2.1672f`, `180°` signed ping, `36`-sample lag metadata, `ERR-11` pin `133=0`) + 2-hour SP-16 thermal/xrun soak (`<= 55 °C` mainline, `0` xruns @ `64×2`, `0` FD leaks).<br>• W11: Release packaging (`SHA256SUMS.txt`, SPDX SBOM, Keep a Changelog `1.1.0`, `INV-FW-03` clean-room audit). | All Gates 1–8 + `WF-01..WF-18` + 2-hour physical soak (`<= 55 °C`, `0` xruns, `0` allocs on Core 3, `0` leaked FDs, `RSS <= 832 MiB`) certified. |

# Product Requirements & Pro Groovebox UX/UI Specification: `SP16:LIVE v3` (`PRD-SP16LIVE-V3-RUST`)

> **Document ID:** `PRD-SP16LIVE-V3-RUST` · **Status:** `FROZEN (Wave 0 — Inception & Spec-First)` · **Version:** `3.0.0-spec`  
> **Repository & Product:** **`labestiaroot/sp16live`** (**`SP16:LIVE v3`**, public `AGPL-3.0-only`, repo root `/` = Rust workspace root, clean-slate **Rust**, `0%` legacy `1×16` code, `0%` C++/JUCE carryover)  
> **Target Platform:** Pioneer DJ TORAIZ SP-16 (`DWX3864`, NXP `MCIMX6Q5EYM10AD` i.MX6Quad rev 1.5, `4× Cortex-A9 @ 996 MHz`, `VFPv3-D32 + NEON`, `1 GiB` DDR3, `0` swap)  
> **OS & ABI Target:** Mainline Linux **`6.12 LTS`** ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel) `6.12.120-sp16`, **`BOOT-CONTRACT v0.2`**, `armv7-unknown-linux-gnueabihf` **`armhf`** hard-float, `VMSPLIT_2G`, RAM-only `ZERO-FLASH` via `sp16boot` + `kexec_ram.ko`)  
> **Display & Touch Surface:** Native `1:1` **`800×480 px`** RGB565 LCD (`CWX4352` LVDS0) + **single-touch resistive `DSX1128`** (minimum touch target `>= 44×40 px` native; zero multi-touch; zero fractional downscaling)  
> **Clean-Room & Safety Policy:** `INV-FW-03` (zero `dm-crypt` key filenames/bytes, zero RFC 1918 LAN IPs — `${SP16_IP}` or `169.254.16.16/16` only, zero local host absolute paths — `${WORKSPACE_ROOT}` / `${CARGO_TARGET_DIR}` only)  
> **Sibling Frozen Specs:** [`ADR-V3-ARCHITECTURE-AND-CRATES.md`](./ADR-V3-ARCHITECTURE-AND-CRATES.md) · [`THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`](./THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md) · [`SP16-HARDWARE-TRUTH-612.md`](./SP16-HARDWARE-TRUTH-612.md) · [`LEGACY-BUGHUNT-LESSONS.md`](./LEGACY-BUGHUNT-LESSONS.md)

---

## 1. Product Identity, Mandate & Platform Partitioning

### 1.1 Product Mandate
**`SP16:LIVE v3`** (`labestiaroot/sp16live`) is a clean-slate, stage-certified **`AGPL-3.0-only` Rust** standalone groovebox OS implementing a native **`16 concurrent Racks × 16 Tracks × 16 Patterns`** (`256` Tracks, `4,096` Patterns) architecture on Pioneer DJ TORAIZ SP-16 hardware running Mainline Linux `6.12 LTS`.

Every architectural, ergonomic, and visual decision in this specification is **frozen** with zero undecided branches:
1. **Native `16×16×16` Concurrency:** All `16` Racks (`R01..R16`) run phase-locked to the master `960` PPQ clock simultaneously on `PLAY`, controlled live via Rack Mute/Solo, Arm Mute Latch, and quantized 3-scope Pattern Launch. Zero legacy `1×16` single-scene execution code or nested `256`-bus wrappers exist.
2. **Pure Rust Core + Mainline `6.12` Hardware Stack:** Audio DSP, sequencer, `16×16` state graph, `clack-host` (`armhf` CLAP 1.2) plugin hosting, `.sixteen` CBOR v2 persistence, and native `800×480` UI renderer are implemented from scratch in Rust (`crates/*`), consuming Mainline `6.12` hardware interfaces through the shared `sp16-hal` C11 FFI boundary (`libsp16_hal.a`, `6.12`-only backend) and `sp16-neon` C11 SIMD kernel (`native/sp16-neon/`).
3. **1-Hand Stage Ergonomics:** Every physical control requires **`0` or `1` modifier maximum** (`Tap`, `Hold + Pad/Step`, or `SHIFT + Control`). **Zero 3-finger chords** exist anywhere in the OS.
4. **Native `800×480` Resistive-First UI:** Pixel-exact `800×480` rendering (`52 px` Persistent Global Header + `364 px` Main Workspace + `64 px` `K1–K6` Encoder Footer), minimum `44×40 px` touch targets, readable native typography (`>= 15 px` body, `>= 18 px` values, `>= 13 px` badges), and unified single-source pickers (`FxPickerSheet`, `SampleBrowser`).

### 1.2 Global Platform Configuration vs. Partitioned Project Data
Strict storage and ownership separation is enforced across all crates:

| Partition | Canonical Path (on USB/eMMC data root) | Scope & Ownership | Contents |
| :--- | :--- | :--- | :--- |
| **Global Platform Config** | `<data_root>/config/sp16live.cbor` | Unit-wide; persists across all projects; never embedded in `.sixteen` bundles | Backlight level (`1..5`), LED dimmer (`1..4`), `DSX1128` 5-point affine touch calibration, ALSA buffer size (`64\|128\|256`), Analog Limiter global default, MIDI port/clock/THRU (`GPIO1_IO05`) routing, Header telemetry mode (`OFF\|DSP\|CPU`), CLAP quarantine cache. |
| **Shared Plugin Library** | `<storage_root>/Plugins/` (USB-first + `/mnt/emmc/Plugins/`) | Ecosystem-shared (`newkernel` `sp16plugins` spec) | `armhf` `.clap` binaries, bundled plugin data, user `.preset` files (`PluginDocs/` for docs). |
| **Partitioned Project Bundle** | `<data_root>/Projects/<name>.sixteen/` | Self-contained per project; zero unit config or host paths | Canonical **`.sixteen` CBOR v2**: `manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor` (zero `rack-*.cbor`), `samples/`, `plugins/`, `source/`. |

Zero hardcoded client identifiers, personal names, RFC 1918 LAN IPs, cryptographic key filenames/bytes, or absolute developer workstation paths are permitted anywhere in `labestiaroot/sp16live`.

---

## 2. Hardware, Mainline `6.12` OS & Boot Contract Baseline

### 2.1 Mainline Linux `6.12 LTS` (`BOOT-CONTRACT v0.2`) Runtime Contract
`SP16:LIVE v3` launches exclusively under Mainline Linux `6.12 LTS` (`labestiaroot/newkernel`, `6.12.120-sp16`, `armhf`) via Tristan's `sp16boot` + `kexec_ram.ko` (`ZERO-FLASH`):

| Contract Surface | Exact Specification |
| :--- | :--- |
| **Launch Manifest (`apps/sp16live/app.ini`)** | `name=SP16:LIVE v3`, `description=SP16:LIVE v3 16x16 Groovebox OS (Linux 6.12 LTS)`, `kernel=6.12`, `exe=launch.sh`, `data=sp16live`. |
| **Self-Contained Runtime Bundle (`apps/sp16live/`)** | Launches `exec "$BOOTMENU_APP_DIR/lib/ld-linux-armhf.so.3" --library-path "$BOOTMENU_APP_DIR/lib" "$BOOTMENU_APP_DIR/sp16live" "$@"` using bundled Bookworm `armhf` shared libs (`libc.so.6`, `libasound.so.2`, `libdrm.so.2`, `libgbm.so.1`, `libEGL.so.1`, `libGLESv2.so.2`, `lib/dri/etnaviv_dri.so`) + `share/alsa/alsa.conf`. |
| **Boot Kernel Cmdline** | `sp16_app=sp16live`, `sp16_source=usb\|emmc`, `sp16_folder=<folder>`, `threadirqs`, `irqaffinity=0-2`. |
| **Watchdog Ownership (`INV-MS-WDG`)** | PID 1 `sp16-wdog` is the **sole** owner of `/dev/watchdog` (`60 s` timeout, resets `k612.boots=0` after `10 s` healthy run). `sp16live` **NEVER** opens or writes `/dev/watchdog`. |
| **Clean Exit & Return to `sp16boot`** | On `[RETURN TO SP16BOOT]`: mute audio (`TX[102]=1`), drain ALSA slave-first (`RED-09`), release DRM master (`DRM_IOCTL_DROP_MASTER`), flush dirty project/config (`fsync`), write `menu` to `/run/sp16-next`, exit `0`. `sp16-app-init.sh` remounts RO, flushes write cache, and triggers WDOG1 `1 s` reset back to `sp16boot`. |
| **Clean Power Off (`Trap C`)** | On `[SAFE POWER OFF]`: mute audio (`TX[102]=1`), drain ALSA (`RED-09`), flush `AtomicFs` (`fsync`), write `poweroff` to `/run/sp16-next`, `sync()` + RO remount verification, and transmit `TX[103]=1` & `TX[119]=0xAA` held `>= 12 ms` (`4 Hz` resend) on final cutoff path. |
| **Zero-Flash Storage Law (`ZERO-FLASH`)** | `/dev/mtd*`, `/dev/ubi*`, `/dev/mmcblk0` (raw), `/dev/mmcblk0boot*`, `/dev/mmcblk0rpmb`, `/dev/subucom_spi0.0` (M1 updater MCU), `/dev/ttymxc1`, and `/dev/mem` are strictly forbidden. Only user FAT32/exFAT data volumes (USB-A `&usbotg` and eMMC `/dev/mmcblk0p1` user partition) are accessed. |

### 2.2 Mainline `6.12` Hardware Interface, 4-Core Pinning & Safety Gate Map

| Subsystem | Mainline `6.12` Device / API & Core Pinning | Hard Hardware Invariant |
| :--- | :--- | :--- |
| **4-Core Cortex-A9 Pinning** | **Core 0:** UI / GLES2 `etnaviv` / Store / Net (`SCHED_OTHER`)<br>**Core 1:** Audio & SDMA IRQs (`sp16-audio-irqs`) + lazy `ForkJoin` (`FIFO 80`) + `DiskStreamer` (`FIFO 45`) + CLAP worker<br>**Core 2:** Panel SPI (`FIFO 90` w/ bounded sleep) + Strip (`FIFO 70`) + MIDI (`FIFO 75`) + `DAC7811` (`FIFO 50`)<br>**Core 3:** `nohz_full=3 rcu_nocbs=3`, `audio-rt` (`FIFO 95`), `<= 7` syscalls/block | Mandatory `spawn_rt_thread()` enforces `FPSCR.FZ \| FPSCR.DN = 0x0300_0000` (RMW bit 24 + bit 25; runtime snapshot reads `0x6300_0010` with flags) on all RT/DSP/CLAP threads. `mlockall(MCL_CURRENT)` only (`MCL_FUTURE` forbidden, `ERR-12`). |
| **Display (`CWX4352` 7" LVDS0)** | `imx-drm` (`/dev/dri/card0`, `800×480` RGB565) + `/dev/dri/renderD128` (`etnaviv` EGL/GLES2 + `eglSwapBuffersWithDamageKHR`) | Native `800×480` `1:1` pixel rasterization (`59.5 Hz` vsync); release DRM master cleanly on exit/crash; zero `ETNA_MESA_DEBUG=perf` in release. |
| **Backlight** | `/sys/class/backlight/pwm-backlight.1/brightness` (DT-verified) | Calibrated steps `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}` (`19, 44, 91, 158, 248`); **NEVER** access `/sys/class/backlight/backlight*` (`INV-MS-BL`). |
| **Front Panel & Touch (`M2 uCOM` + `DSX1128`)** | `/dev/spidev0.1` (`ECSPI1` CS1 native `SS1`, `SPI_MODE_1`, `1.5 MHz`, `32`-bit `swab32` + `SPI_CS_WORD` PIO, `128 B` cyclic @ `3 ms`, Core 2 `FIFO 90` w/ bounded sleep) | Prime + gate on `XREADY2` (`GPIO5_IO31`). Clamp RGB LEDs `TX[1..96]` strictly `<= 74` (`0x4A`); dimmer `TX[110]` in `1..4`; `TX[119]=0xAA`; CRC-16/X-25 `[124..125]`; `POWER` read from **`RX[5] bit 4 == 0`** (`>= 50 ms` debounce, never `RX[62]`); `DSX1128` touch decoded from **`RX[0x2C..0x2F]`** (`4`-sample `12 ms` debounce, `jumpMax=48`, affine `\|det\| >= 1e-6`). Zero `/dev/input/ts0`, zero multi-touch (`ERR-01`). |
| **Touch Strip (`AD7147`)** | `/dev/spidev2.0` (`ECSPI3` CS0, `SPI_MODE_3`, `1.5 MHz`, `32`-bit single-reg CS frame @ `3 ms`) | Never issue reset stall (`CDC-SPI-32` `0x40017006UL`); smooth single-finger position (`0..127`) + touch release edge. |
| **Triple-SSI Audio (`44,100 Hz`)** | ALSA `imx-sp16` opened by card name: `hw:ak4458audio,0` (SSI1 `16ch S16_LE TDM256` even slots `12/14` Main, `8/10` Out 3-4, `4/6` Out 5-6, `0/2` Out 7-8); `hw:ak4452audio,0` (SSI2 clock master `2ch S24_LE` Phones/Line In); `hw:ak4452audio,1` (SSI3 slave `2ch S24_LE` Prophet-6 Send/Return) | **NEVER `snd_pcm_link()`**, **NEVER re-rate `PLL4` (`45.1584 MHz`)**, **NEVER `alsactl restore`**; single-process owner; `64`-frame DSP blocks (`64×2` SSI1 / `64×4` SSI2-3 baseline; `64\|128\|256` user-selectable headroom in Utility); **slave-first teardown (`RED-09`)**: `ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p`. |
| **Prophet-6 Analog Filter (`DAC7811`)** | `/dev/spidev4.0` (`ECSPI5` CS0, `SPI_MODE_1`, `1.5 MHz`, MSB-first `0x1000 \| code`) + `GPIO_V2` | `DAC7811` clamped strictly `[4..3276]` (`0x0085d450` LUT + `>= 50 ms` slew); `sendGain=0.5f`, `returnGain=2.1672f`, `180°` phase negate, strictly signed ping corr (no `abs()`), `36`-sample net lag metadata; `SEL_xDSF_THRU` (`GPIO5_IO05` pin `133`) locked `= 0` (`ERR-11`). |
| **GPIO (`libgpiod` / `GPIO_V2`)** | `/dev/gpiochip*` (named lines) | **NEVER** touch `GPIO3_IO29` (pin `93`, `SABRESD_POWER_OFF`) (`H-05`). `GPIO1_IO05` (`MIDI_PASS`) reset to `0` on exit. |
| **DIN MIDI & USB** | ALSA RawMIDI (UART2 `31250` baud, PIO `rx-trigger-level=1`); USB-A Host (`&usbotg`, FAT32/exFAT + USB MIDI/Audio); USB-B Gadget (`S1R72V27` `2b73:0015` when enabled) | Open by ALSA card name; safe unmount on `USB STOP`; never export raw `/dev/mmcblk0`. |
| **Network** | `eth0` (`fec` + `LAN8720A-CP`, `100Base-TX`, IPv4-only) | Non-blocking background DHCP/link-local (`169.254.16.16/16`) via `sp16-app-init.sh`; zero boot delay; `${SP16_IP}` only; `STAGE_LOCK = ON` (`0` TCP admin ports). |

---

## 3. Domain Model & `16×16×16` Concurrent Engine Architecture

### 3.1 Canonical Hierarchy (`Project -> 16 Racks -> 16 Tracks -> 16 Patterns`)

```text
Project (Layer 0 — Global Resources)
 ├── ProjectSettings { bpm: 40.0..300.0, swing_pct: 0..75, pattern_quantize, pad_quantize,
 │                     rec_quantize, launch_mode_default: Layered | Exclusive, analog_limiter: bool }
 ├── GlobalSendA { return_level: 0..127, fx_chain: [Option<FxSlot>; 3] }
 ├── GlobalSendB { return_level: 0..127, fx_chain: [Option<FxSlot>; 3] }
 ├── MasterBus   { master_level: 0..127, cue_level: 0..127, cue_mix: 0..100,
 │                 fx_chain: [Option<FxSlot>; 4], analog_limiter_stage }
 ├── AfsOwner    { None | Master | Rack(u8) | Track { rack: u8, track: u8 } }  // Singleton maxActive=1
 ├── Arrangement { rows: Vec<ArrangerRow> (max 999) }
 │    └── ArrangerRow { name, rack_mask: u16, pattern_per_rack: [u8; 16], repeats: 1..99, bpm_override: Option<f32> }
 ├── SamplePool  { content-addressed PCM buffers, RAM hard cap 448 MiB + DiskStream (StreamRing) }
 └── Racks: [Rack; 16] (R01..R16 — Flat 1:1 Stereo Rack Buses; ZERO nested 256-bus matrix)
      ├── RackBus { name, color: 0..15, volume: 0..127, pan: -64..+64, mute: bool, solo: bool,
      │             send_a: 0..127, send_b: 0..127, out_assign: OutRoute, launch_mode: Layered | Exclusive }
      ├── RackFxChain: [Option<FxSlot>; 3]   // 3 independent Rack FX slots (FX1..FX3)
      ├── ChokeGroups: [1..8]                // Strictly scoped to this Rack R_r
      └── Tracks: [Track; 16] (T01..T16 — 256 Tracks total)
           ├── TrackMeta { name, color: 0..15, mute: bool, solo: bool, mute_mode: Sound | Steps,
           │               choke_group: 0..8, volume: 0..127, pan: -64..+64, send_a: 0..127, send_b: 0..127,
           │               out_assign: OutRoute (RackBus | Main | Out34 | Out56 | Out78 | Mono3..8) }
           ├── Source: TrackSource::Sample(SampleCfg + SliceCfg + ScaleCfg)
           │         | TrackSource::Thru(ThruCfg)
           │         | TrackSource::Midi(MidiCfg)
           │         | TrackSource::ClapInstrument(ClapInstCfg)
           ├── AmpEnv { attack, hold, decay, sustain, release, mode: OneShot | Gate | Loop }
           ├── Lfo    { wave, rate_or_sync, depth, phase, target: LfoTarget }
           ├── TrackFxChain: [Option<FxSlot>; 3]  // 3 fully independent FX slots (FX1, FX2, FX3)
           └── Patterns: [Pattern; 16]            // 4,096 Patterns total; each 1..64 steps, polymeter scale,
                                                  // per-step triggers, vel, prob, micro-timing, P-locks, motion lanes
```

### 3.2 Resource Pools & Bounded DSP Budget
- **Global Voice Pool:** `64` simultaneous stereo voices shared across all `16` Racks (`4`-tier priority stealing: unmuted lowest-age / quietest released tail first, mandatory `16`-sample clickless fade-out).
- **FX Slot Topology & Active Pool:**
  - Track FX: `3` independent slots (`FX1`, `FX2`, `FX3`) per Track (`ActiveTrackFxPool` capped at **`64`** simultaneously instantiated Track FX chains across active Racks; muted/empty Racks allocate `0` DSP CPU).
  - Rack Bus FX: `3` independent slots (`FX1`, `FX2`, `FX3`) × `16` Racks = `48` slots.
  - Global Buses: `Send A` (`3` slots) + `Send B` (`3` slots) + `Master` (`4` slots) = `10` slots.
  - **Built-in FX Catalog (Stock + Studio DSP) + Inline CLAP FX:** Every FX slot across Track, Rack, Send A/B, and Master accepts any Stock FX, Studio FX, or `armhf` CLAP Effect through the single unified `FxPickerSheet`.
- **DSP Budget Governor:** Real-time audio-block telemetry measures rolling `p99` DSP utilization against the `64`-frame period deadline (`1,451.25 µs` @ `44.1 kHz`). Soft warning badge at **`80%`**; hard guard at **`85%`** blocks adding new heavy FX/CLAP instances with a clear toast (`DSP BUDGET LIMIT (85%) — BYPASS OR FREE A SLOT`) to guarantee **`0 XRUNs`**.

---

## 4. Domain Invariants (`INV-V3-01` .. `INV-V3-18`) & Formal State Machines

### 4.1 Frozen Domain Invariants

| ID | Invariant Name | Deterministic Rule & Verification Mechanism |
| :--- | :--- | :--- |
| **`INV-V3-01`** | **Always-Running `16×16` Concurrency (`0%` Legacy `1×16`)** | Every populated Rack `R01..R16` executes phase-locked to the master PPQ clock on `PLAY`. Switching focus, editing Track View, opening `SampleBrowser`, or browsing `FxPickerSheet` never interrupts playback on any Rack. |
| **`INV-V3-02`** | **Muted-Rack Zero-Cost Gate & Phase-Locked Unmute** | When Rack `r` is muted and its post-FX output stays `< -90 dBFS` (`3.162e-5`) for `4` consecutive audio blocks, Rack `r` enters `MutedZeroCost` (`0%` voice/FX CPU), while its PPQ sequencer clock stays strictly phase-locked so unmuting enters sample-accurately on the beat. |
| **`INV-V3-03`** | **1-Hand Ergonomics Law (`<= 1` Modifier Max)** | Every hardware shortcut uses `0` modifiers (`Tap`) or `<= 1` modifier (`Hold <Key> + Pad/Step` or `SHIFT + Control`). **Zero 3-finger chords** exist anywhere in the input router (compile-time verified `modifier_mask.count_ones() <= 1`). |
| **`INV-V3-04`** | **No-Hidden-Timer Navigation & Explicit Utility** | `HOME` tap ALWAYS navigates immediately to `Home/Perform` (zero long-press timer, zero double-tap delay). `SHIFT + HOME` ALWAYS opens `Utility`. |
| **`INV-V3-05`** | **Persistent `52 px` Global Header (Never Hidden)** | The `52 px` Global Header (`y = 0..51`) renders persistently across every screen, picker, browser, and modal (except fullscreen 5-point `Touch Cal` calibration capture, which exits immediately on `BACK` or completion). |
| **`INV-V3-06`** | **Resistive Touch Ergonomics Floor (`800×480` Native)** | All coordinates are native `800×480 px` integer pixels. Every interactive touch control is **`>= 44×40 px`**; typography enforces **body `>= 15 px`, values `>= 18 px`, badges `>= 13 px`**. Zero multi-touch gestures exist. |
| **`INV-V3-07`** | **No-Push-Encoder Reset Parity (`K1–K6`)** | Because physical encoders `K1–K6` have no push switch, **`SHIFT + Tap K-column`** (`1..6`) deterministically resets the bound parameter to its default value across every screen and modal. |
| **`INV-V3-08`** | **3 Independent Track FX Slots & Clickless Reorder** | Every Track exposes `3` independent FX slots (`FX1`, `FX2`, `FX3`) supporting independent load, bypass, swap, remove, and drag-reorder with `~10 ms` (`441`-sample) equal-power crossfade and `0` RT heap allocations. |
| **`INV-V3-09`** | **Sole App-Wide `FxPickerSheet` & Exact Target Breadcrumb** | `FxPickerSheet` is the **only** FX selection UI in the entire OS (Track `FX1..3`, Rack `FX1..3`, Send A/B, Master), always displaying `[ALL \| STOCK \| STUDIO \| PLUGIN]` with inline CLAP FX, category chips, `[BYPASS]`/`[REMOVE]`, and explicit target breadcrumb (`Rxx·Tyy·FXn`, `Rxx·RACK·FXn`, `SEND A·FXn`, `MASTER·FXn`). |
| **`INV-V3-10`** | **Immutable `SoundTarget` & Live Kit-Build `SampleBrowser`** | `SampleBrowser` anchors below the `52 px` Header with an explicit `SoundTarget { rack, track }`. Pressing `PAD 1..16` switches `SoundTarget.track` and auditions live **without closing** `SampleBrowser`; `HOLD SCENE + Pad R` switches `SoundTarget.rack` live. |
| **`INV-V3-11`** | **Visual `4×4` Arranger Rack Mask (Zero Raw `uint16`)** | Arranger rows expose Rack enable/disable exclusively via a visual `4×4` Rack Mask pad picker (`R01..R16` tiles + per-Rack `P01..P16` pattern selector). Raw `uint16` numeric/hex bitmasks are prohibited in all UI surfaces. |
| **`INV-V3-12`** | **Per-Rack Choke Isolation & Global Exclusive Prophet-6 AFS** | `ChokeGroup (1..8)` is strictly isolated per Rack (`R_r` never chokes `R_q` for `q != r`). `Prophet-6 AFS` enforces `maxActive = 1` project-wide (`Master \| Rack(r) \| Track(r,t)`) with deterministic `Busy` modal + `256`-sample clickless handoff; `GPIO5_IO05` pin `133 = 0` permanently (`ERR-11`). |
| **`INV-V3-13`** | **Zero-Allocation RT Audio & Lock-Free Control Plane** | Audio callback thread executes with **zero heap allocations**, **zero mutex locks**, **zero disk/syscall I/O**, `<= 7` syscalls/block, and **`FPSCR.FZ \| FPSCR.DN = 0x0300_0000`**. All UI->Audio mutations pass over bounded lock-free SPSC ring buffers (`RetireQueue` frees dropped DSP/CLAP objects strictly off-RT). |
| **`INV-V3-14`** | **Arm Mute Latch Atomicity** | When `SHIFT + MUTE` arms Mute Latch, subsequent Rack/Track mute toggles stage into `pending_mute_mask` (visual blinking amber border) without altering audio until the quantized bar/beat boundary (or manual commit), where all staged mutes flip in the exact same audio block. |
| **`INV-V3-15`** | **Acyclic Routing & Sidechain DAG Validation** | Any sidechain or bus routing mutation is validated via topological cycle check before commit; cycles are rejected deterministically with zero audio disruption. |
| **`INV-V3-16`** | **Atomic `.sixteen` CBOR v2 Persistence & Storage Fault Guard** | All saves use canonical `<name>.sixteen/` (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/`) via FAT32 `6`-phase `B.commit` WAL (`pre-read recover()` before `carry_over()`, `fsync(file+dir)`, `B.orphan-*` preservation, ban `rack-*.cbor`). Free space `< 256 MiB` on eMMC aborts writes cleanly. Legacy `.sixteen` v1 import is strictly read-only. |
| **`INV-V3-17`** | **`armhf` CLAP Out-of-Process Gate & Crash Isolation** | Every `.clap` binary under `Plugins/` is validated via sealed `memfd_create` + ELF32 `armhf`/VFPv3-D32 preflight + out-of-process `sp16-clap-probe` prior to `dlopen()`. Failing plugins enter `ManuallyDrop` quarantine charged to the `128 MiB` CLAP budget; missing plugins remain bypassed placeholders preserving opaque state bytes. |
| **`INV-V3-18`** | **Hardware Survival & `BOOT-CONTRACT v0.2` Compliance** | `sp16_safety_preflight` passes `100%` (`0` `BLOCK`/`WARN`): `H-05`, `ERR-11`, `ERR-12`, `INV-MS-BL`, `INV-MS-WDG`, `RED-09`, `CDC-SPI-32`, `SPI-LED-CLAMP <= 74`, `DAC7811 [4..3276]`, `POWER RX[5] bit 4`, `Trap C`, `ZERO-FLASH`, `INV-FW-03`. |

### 4.2 Formal State Machines

#### A. Rack Execution & Zero-Cost Gate State Machine
```text
  [Empty: has_content == false]
       │ (Sample/CLAP/MIDI/Pattern added)
       ▼
  ┌───────────────────────────┐   Unmute / Quantized Launch   ┌───────────────────────────┐
  │ MutedZeroCost             │ ────────────────────────────► │ ActiveRunning             │
  │ Voices/FX = 0% CPU        │                               │ Voices + RackBus + FX1..3 │
  │ PPQ Sequencer = LOCKED    │ ◄──────────────────────────── │ active_racks_mask[r] = 1  │
  └───────────────────────────┘   Energy < -90 dBFS (4 blks)  └───────────────────────────┘
       ▲                                                                   │
       │ (All tails decayed)                                               │ Mute / Solo-Dim
       └──────────────────────── TailDecay (16-smp ramp / FX tail) ◄───────┘
```

#### B. Pad Mode & Layer State Machine
```text
  Layers (toggled via SCENE Tap):
    - TRACK_LAYER (default): Pads 1..16 address Tracks T01..T16 of active_rack.
    - RACK_LAYER (SCENE LED ON): Pads 1..16 address Racks R01..R16.

  Pad Modes (mutually exclusive active mode; TRACK_LAYER):
    - PLAY_NORMAL (default): Pads trigger & velocity-play T01..T16.
    - SILENT_TRACK (Tap TRACK toggle): Pads select T01..T16 silently (0 audio trigger).
    - MUTE_MODE (Tap MUTE toggle): Pads mute/unmute T01..T16 (or R01..R16 on RACK_LAYER).
    - SLICE_MODE (Tap SLICE toggle): Pads trigger slices 1..16 of active Track (BAR 1..4 = bank).
    - SCALE_MODE (Tap SCALE toggle): Pads play pitched scale notes of active Track (BAR 1..4 = octave).

  Momentary Holds (1 modifier; revert immediately on release):
    - HOLD SCENE + Pad R  -> Instant jump active_rack = R (from ANY screen).
    - HOLD TRACK + Pad T  -> Instant silent select active_track = T (0 trigger, from ANY screen).
    - HOLD MUTE  + Pad N  -> Solo toggle N (Rack N on RACK_LAYER, Track N on TRACK_LAYER).
    - HOLD PATTERN + Step P -> Quantized pattern select P using visible SCOPE (ALL|RACK|TRK).
    - HOLD STEP S + Turn K1..K6 -> P-Lock edit on Step S.
```

#### C. Arm Mute Latch State Machine (`SHIFT + MUTE`)
```text
  [OFF] ──(SHIFT + MUTE)──► [ARMED: pending_rack_mutes / pending_track_mutes staged on Pad taps]
                                 │
              ┌──────────────────┴──────────────────┐
              ▼ (Quantized Bar/Beat OR Commit tap)   ▼ (BACK / Cancel)
        [ATOMIC COMMIT in single audio block]   [DISCARD STAGED]
              │                                      │
              └──────────────────► [OFF] ◄───────────┘
```

---

## 5. 1-Hand Physical Ergonomics Constitution (`<= 1` Modifier Max, ZERO 3-Finger Chords)

Every single physical button, encoder, pad, step key, strip, and filter knob on the Pioneer DJ TORAIZ SP-16 has one deterministic, non-overlapping behavior across `Tap`, `Hold + Control`, and `SHIFT + Control`:

| Physical Control | `Tap` (0 Modifiers) | `Hold + Pad / Step / Encoder` (1 Modifier) | `SHIFT + Control` (1 Modifier) |
| :--- | :--- | :--- | :--- |
| **`HOME`** | **ALWAYS Home/Perform** (`[PERF]`). Zero hidden hold timers or double-tap delays. | None (explicitly prohibited to guarantee zero latency on Tap). | **Utility** screen (`[⚙]`). |
| **`SCENE`** | **Rack Layer toggle** (`RACKS 1..16` ↔ `TRACKS 1..16` on Pads and Home `4×4` Matrix). | **`HOLD SCENE + Pad R (1..16)`** = **Instant jump to Rack `R`** from ANY screen without closing current screen (updates `SoundTarget.rack` in `SampleBrowser`, updates `[Rxx · TRACKS]` in Mixer). | **Mixer (`[RACKS 1-16]` view)**. |
| **`TRACK`** | **Silent Track Pad Mode toggle** (when active, `TRACK` LED lit amber: Pads `1..16` select `T01..T16` silently with zero audio trigger; tapping `TRACK` again returns to Normal Velocity Play). | **`HOLD TRACK + Pad T (1..16)`** = **Momentary Silent Select** of Track `T` (zero audio trigger) from ANY screen or pad mode. | **Track View** (`[TRK]`). |
| **`PATTERN`** | **Sequencer** screen (`[SEQ]`). | **`HOLD PATTERN + Step P (1..16)`** = **Quantized Pattern Select `P01..P16`** with persistent visible **`SCOPE: ALL \| RACK \| TRK`** bar while held (tap `SCOPE` pill or turn `Selector` while holding `PATTERN` to cycle scope). | **Length / Polymeter Mode** (activates persistent amber banner; `STEP 1..16` set exact end-step `1..64`, `BAR 1..4` set page, `[DONE]`/`BACK` exits). |
| **`MUTE`** | **Mute Pad Mode toggle** (Pads mute/unmute Racks on Rack Layer or Tracks on Track Layer; stages into latch if Arm Mute Latch is active). | **`HOLD MUTE + Pad N (1..16)`** = **Solo toggle** (Rack `N` on Rack Layer, Track `N` on Track Layer). | **Arm Mute Latch toggle** (buffers mute changes across Racks/Tracks and commits atomically on quantized bar/beat or manual commit). |
| **`SLICE`** | **Slice Pad Mode toggle** (Pads `1..16` trigger slices of active Track; `BAR 1..4` switches slice banks `1..64`). | None. | **ALWAYS opens `Set Slice` editor** for active Track. |
| **`SCALE`** | **Scale Pad Mode toggle** (Pads `1..16` play active Track chromatically/in scale; `BAR 1..4` shifts octave). | None. | **ALWAYS opens `Set Scale` editor** for active Track. |
| **`BACK`** | Close topmost sheet/modal, or navigate up one level (preserving scroll/tab state); on Home Rack Layer returns to Track Layer. | None. | **Global Undo** (`>= 64`-entry transaction stack; toast confirms undone action). |
| **`Selector` (Turn)** | Context-primary navigation/scroll/focus (Track View signal chain focus `[SRC]->[ADSR]->[LFO]->[FX1..3]`, browser list scroll, mixer strip select, waveform H-zoom). | While `HOLD PATTERN`: cycles `SCOPE: ALL \| RACK \| TRK`. | Secondary axis (waveform V-zoom, fast-page list scroll `×8`). |
| **`SelectorPush` (Press)** | Confirm / Load / Enter focused item (loads highlighted sample/FX, focuses highlighted Rack/Track/Module). | None. | **1-Hand Context Action Sheet** (`COPY`, `PASTE`, `DUP`, `SWAP`, `CLEAR`, `RENAME`, `REDO`) bound to current focused entity (`Rack`, `Track`, `Pattern`, `FX Slot`, or `Arranger Row`). |
| **`K1–K6` Encoders (No Push Switch)** | Turn = adjust bound parameter `1..6` of active Footer page. Touch-tap K-column `1..6` = focus/direct touch-drag. | **`HOLD STEP S + Turn K1..K6`** = **Parameter Lock (P-Lock)** on Step `S` (Footer owner bar switches to `P-LOCK · STEP S`). | **`SHIFT + Turn K1..K6`** = Fine Tune (`10×` resolution). **`SHIFT + Tap K-column (1..6)`** = **Reset parameter to default**. |
| **`PAD 1..16`** | Act according to active Layer & Pad Mode (`PLAY_NORMAL`, `SILENT_TRACK`, `MUTE`, `SLICE`, `SCALE`, or `RACK_LAYER`). Inside `SampleBrowser`: **switches `SoundTarget.track` & auditions live without closing browser**. | Combined only as target of `HOLD SCENE`, `HOLD TRACK`, or `HOLD MUTE`. | `SHIFT + Pad 1..16` = Quick-select Track/Rack Color swatch when in Rename/Color sheet; otherwise no-op (prevents accidental triggers while holding `SHIFT`). |
| **`STEP 1..16`** | Toggle step trigger `1..16` of active Bar on `(active_rack, active_track, active_pattern)`. In Length/Polymeter mode: sets exact pattern end-step. | **`HOLD STEP S`** = P-Lock inspect/edit for Step `S` (`K1–K6` bind to step locks). | **`SHIFT + STEP S`** = Clear all P-Locks on Step `S` (preserves trigger; toast confirms). |
| **`BAR 1..4`** | Select Bar page `1..4` (`steps 1..16`, `17..32`, `33..48`, `49..64`); slice bank `1..4` in `SLICE` mode; octave bank in `SCALE` mode; channel bank `1-8`/`9-16` in Mixer. | None. | **`SHIFT + BAR 1..4`** = Set active pattern length directly to `1 / 2 / 3 / 4` bars (`16 / 32 / 48 / 64` steps). |
| **`PLAY`** | Start / Pause master transport (phase-locks all populated Racks). | None. | **Re-sync / Restart** from Bar `1` Beat `1` without stopping audio engine. |
| **`STOP`** | 1st tap = Stop transport (FX tails ring naturally); 2nd tap within `1.0 s` = silence ringing voices. | None. | **Panic** (immediate All-Notes-Off, `16`-sample voice hard fade, flush all delay/reverb/CLAP tails, transmit MIDI CC 123 on all `16` channels). |
| **`REC`** | Toggle Live Pad/Step Record arm (`REC` LED solid red). | None. | Toggle **Motion Record** arm (`K1–K6` and Touch Strip write automation lanes). |
| **Touch Strip `MODE`** | Cycle Touch Strip mode (`PITCH \| REPEAT \| USER 1 \| USER 2 \| XY FX`). | None. | Open **Touch Strip Assignment Sheet** (`USER 1/2` & `XY FX` macro mapping). |
| **Touch Strip `HOLD`** | Latch current Touch Strip position/repeat value (`HOLD` LED lit). | None. | Release/reset latched Touch Strip to neutral center. |
| **Touch Strip Ribbon** | Single-finger continuous modulation (`AD7147` `3 ms` polling). | None. | Fine modulation range (`0.25×` depth). |
| **Prophet-6 `ACTIVE`** | Toggle Prophet-6 Analog Filter bypass/engage on current exclusive owner (opens `AFS Owner Busy` modal if owned elsewhere). | None. | Open **Prophet-6 AFS Routing & Owner Sheet** (`Master \| Rack r \| Track (r,t)`). |
| **Prophet-6 `DRIVE/HP/LP/RES`** | Real-time analog filter controls (`LP` -> `DAC7811` `[4..3276]`, `50 ms` slew). | None. | Fine cutoff/resonance readout overlay in Footer owner bar. |
| **`USB STOP`** | Safe USB-A unmount (`sync()` + `umount2`, toast `USB SAFE TO REMOVE`; prompts cleanly if active project streams from USB). | None. | Re-scan / remount USB-A volume and refresh sample/CLAP index. |
| **`POWER`** | Short tap (`< 1.5 s`) ignored (prevents accidental stage power-off). | Hold `>= 1.5 s` (`RX[5] bit 4 == 0`, `>= 50 ms` debounce) opens **Power / Exit Sheet** (`[SAVE & POWER OFF]`, `[RETURN TO SP16BOOT]`, `[CANCEL]`). | None. |

---

## 6. Native `800×480` Display System, Typography & Persistent Chrome

### 6.1 Industrial Visual Grammar & Resistive Ergonomics Floor
- **Native Canvas:** Exact `800×480 px` integer coordinate grid (`4 px` base spacing unit, rigid `0–2 px` corner radii, crisp `1–2 px` outlines, dark high-contrast stage palette `TORAIZ PRO STUDIO` optimized for `CWX4352` LVDS RGB565 legibility under dark booth lighting).
- **Minimum Native Touch Target:** Every interactive button, tab, tile, row, chip, and fader column MUST be **`>= 44×40 px`**.
- **Minimum Native Typography:**
  - **Numeric / Parameter Values:** **`>= 18 px`** crisp semi-bold monospace/tabular (`BPM`, `K1–K6` values, `Peak dB`, step lengths).
  - **Primary Body / Labels / Names:** **`>= 15 px`** crisp medium sans (`Rack/Track` names, FX names, sample filenames, buttons).
  - **Badges / Micro-Tags / Breadcrumbs:** **`>= 13 px`** crisp bold uppercase (`R02`, `P01`, `▶R01`, `STK`, `CLAP`, `M`, `S`, `FX:3`).
  - Zero sub-`13 px` text exists anywhere in `SP16:LIVE v3`.
- **Single-Touch Only:** Zero pinch-zoom, zero two-finger scroll, zero hover states. Every scrollable list provides both single-finger touch drag (with `8 px` drag threshold to prevent accidental taps) AND explicit `>= 44×44 px` scroll/page controls + hardware `Selector` rotation.

### 6.2 Exact 3-Region Persistent Chrome (`52 + 364 + 64 = 480 px`)

```text
y = 0..51    ┌───────────────────────────────────────────────────────────────────────────────┐ 52 px
             │ [■ R02 DRUMS·P01] [■ T04 KICK] [▶R01] │ 128.0 BPM  │ [PERF][TRK][MIX][FX][SONG][⚙] │ (NEVER HIDDEN)
             │   176×44 px        120×44 px   48×44  │ 004:2:09   │  6 × (48×44 px)          │
y = 52..415  ├───────────────────────────────────────────────────────────────────────────────┤ 364 px
             │                                                                               │
             │                        MAIN WORKSPACE BODY (800×364 px)                       │
             │        (Screens, FxPickerSheet, SampleBrowser, Context Action Sheet)          │
             │                                                                               │
y = 416..435 ├───────────────────────────────────────────────────────────────────────────────┤ 20 px
             │ R02·T04 · PLAYBACK             [SHIFT: FINE / TAP=RESET]       [1/3][2/3][3/3] │ Owner/Page Bar
y = 436..479 ├─────────────┬─────────────┬─────────────┬─────────────┬─────────────┬─────────┤ 44 px
             │ K1 (131×44) │ K2 (131×44) │ K3 (131×44) │ K4 (131×44) │ K5 (131×44) │ K6      │ 6 Columns
             └─────────────┴─────────────┴─────────────┴─────────────┴─────────────┴─────────┘ (Total: 480 px)
```

#### Region 1 — Persistent Global Header (`y = 0..51`, `h = 52 px`, `w = 800 px`, NEVER Hidden)
| Slot | X Range | Size (`W×H`) | Content & Interaction |
| :--- | :---: | :---: | :--- |
| **Rack Pill** | `4..179` | `176×44 px` | `[■ R02 DRUMS · P01]`: Rack color swatch, `R02` (`15 px`), Rack name (`13 px`), active pattern `P01` (`13 px`). Tap toggles Rack Layer or opens quick Rack jump strip. |
| **Track Pill** | `184..303` | `120×44 px` | `[■ T04 KICK]`: Track color swatch, `T04` + name (`15 px`). Tap jumps to `Track View` (or toggles Silent Track info if already in Track View). |
| **Playing Badge** | `308..355` | `48×44 px` | Conditional live indicator: shows **`▶R01`** (green pulse, `13 px`) when primary playing Rack differs from focused Rack, **`▶4R`** when `>1` Racks run concurrently, or compact `DSP%` when stopped. Tap focuses playing Rack / Active Racks. |
| **BPM / Pos / Transport** | `360..491` | `132×44 px` | Top: `128.0` (`18 px` bold) + `BPM` (`13 px`); Bottom: `004:2:09` (`13 px` tabular) + Play/Rec dot. Tap opens **Tempo / Quantize / Swing** sheet. |
| **6 Primary Nav Pills** | `498..795` | `6 × 48×44 px` (`2 px` gaps) | **`[PERF]`** (`Home/Perform`), **`[TRK]`** (`Track View`), **`[MIX]`** (`Mixer`), **`[FX]`** (`FX & Global Buses`), **`[SONG]`** (`Arranger`), **`[⚙]`** (`Utility`). Active tab highlighted with `2 px` top/outer accent bar. |

*Pixel sum audit:* `4 + 176 + 4 + 120 + 4 + 48 + 4 + 132 + 6 + (6×48 + 5×2) + 4 = 800 px`. Every slot `>= 48×44 px`.

#### Region 2 — Main Workspace Body (`y = 52..415`, `h = 364 px`, `w = 800 px`)
Hosts the active screen or anchored sheet (`FxPickerSheet`, `SampleBrowser`, `Context Action Sheet`, `Tempo/Quantize Sheet`, `AFS Busy Modal`). Transient toasts render as a `36 px` non-blocking banner anchored at `y = 56` (`z-index` top, `2.0 s` auto-dismiss, tap-to-dismiss) without obscuring the Global Header.

#### Region 3 — `K1–K6` Encoder Footer (`y = 416..479`, `h = 64 px`, `w = 800 px`)
- **Owner / Page Bar (`y = 416..435`, `h = 20 px`):**
  - Left (`x = 4..399`): Exact active encoder owner (`R02·T04 · PLAYBACK`, `R02·T04·FX2 · STUDIO EQ`, `P-LOCK · STEP 05`, `MIXER · R02`, `SAMPLE BROWSE`) in `13 px` bold.
  - Center (`x = 400..619`): Active modifier banner (`SHIFT: FINE / TAP COL=RESET` while `SHIFT` held; `LATCH ARMED` when Mute Latch armed; `SCOPE: RACK` while `PATTERN` held).
  - Right (`x = 620..795`): Page tabs (`PAGE 1/3`, tap advances page; `SHIFT + PAGE` reverses).
- **6 Encoder Columns (`y = 436..479`, `h = 44 px`):**
  - `6` equal columns (`131×44 px` each, `2 px` gaps, `2 px` outer margins -> `2 + 6×131 + 5×2 + 2 = 800 px`).
  - Each column shows: parameter name (`13 px` top), value (`18 px` center-bottom), `3 px` proportional/bipolar bar at `y = 476..478`, amber P-lock indicator pip when locked.
  - **Touch behavior:** Tap column selects/drags value; **`SHIFT + Tap column`** resets parameter to default (`INV-V3-07`).

---

## 7. Complete Core Screen & Unified Sheet Specifications (`800×364 px` Body)

### 7.1 Home / Perform (`[PERF]` / `HOME` Key)
- **Persistent `16 Mini-Racks Bar` (`y = 52..103`, `h = 52 px`):**
  - `16` horizontal tiles across `800 px`: each tile **`48×44 px`** (`x = 1..798`, `2 px` gaps -> `16×48 + 15×2 = 798 px`).
  - Displays `R01..R16` (`13 px` bold), Rack color top strip (`3 px`), live mini stereo VU meter, active play dot, and `M`/`S` state overlay.
  - Single tap immediately selects Rack `R` (updating Global Header Rack Pill + Main Matrix below) with zero audio interruption.
- **Matrix Control Sub-Header (`y = 104..143`, `h = 40 px`):**
  - Left (`x = 4..439`): Active matrix context (`R02 DRUMS · 16 TRACKS` or `16 RACKS OVERVIEW · 4 ACTIVE`) in `15 px` bold.
  - Right (`x = 444..795`): Mode toggle **`[TRACKS 4×4]`** (`120×40 px`) | **`[RACKS 4×4]`** (`120×40 px`) (synced 1:1 with physical `SCENE` button) + **`[LATCH]`** status badge (`96×40 px`, tap toggles/commits Arm Mute Latch).
- **Large Switchable `4×4` Matrix (`y = 144..415`, `h = 272 px`, `x = 4..795`, `w = 792 px`):**
  - `4×4` grid matching physical `PAD 1..16` layout (bottom-left `1` to top-right `16`).
  - Each tile = **`195×64 px`** (`4×195 + 3×4 = 792 px`; `4×64 + 3×4 = 268 px`, `2 px` top/bottom pad).
  - **`TRACKS 4×4` Mode:** Shows `T01..T16` (`15 px`), Track name (`15 px`), source badge (`SMP|THRU|MIDI|CLAP`, `13 px`), active pattern (`P01`), FX count (`FX:3`), stereo mini-VU bar, Mute/Solo badge. Tap selects Track; `2nd tap` or `[TRK]` enters Track View.
  - **`RACKS 4×4` Mode:** Shows `R01..R16` (`15 px`), Rack name (`15 px`), populated track count (`12/16`), launch mode badge (`LAY|EXC`, `13 px`), live `rackPeak[r]` stereo VU, Mute/Solo badge. Tap focuses Rack; `SelectorPush` enters that Rack's Track `4×4` view.
- **Default `K1–K6` Mapping:** `RACK/TRK VOL`, `PAN`, `SEND A`, `SEND B`, `CUTOFF/FILTER`, `SWING`.

### 7.2 Track View (`[TRK]` / `SHIFT + TRACK`)
- **Top Identity & Source Action Bar (`y = 52..103`, `h = 52 px`):**
  - Left: `[T04 KICK]` (`15 px` bold) + **`[✎]`** Rename button (`44×44 px`) + Source Type switcher **`[SMP|THRU|MIDI|CLAP]`** (`112×44 px`) + **`[MUTE: SND|STP]`** (`104×44 px`) + **`[CHK: 1]`** (`68×44 px`).
  - Right: **`[BROWSE]`** (`96×44 px` -> opens `SampleBrowser` bound to `{active_rack, active_track}`) + **`[SAMPLE]`** (`96×44 px` -> opens Sampling/Edit).
- **Horizontal Signal-Flow Chain (`y = 104..183`, `h = 80 px`):**
  - Exact `6`-node chain with explicit right-pointing arrows: **`[SRC] → [ADSR] → [LFO] → [FX1] → [FX2] → [FX3]`**.
  - `6` module cards × **`118×68 px`** (`16 px` arrow gutters -> `6×118 + 5×16 = 788 px`, centered `x = 6..793`).
  - **`FX1`, `FX2`, `FX3` are 3 fully independent FX slots:**
    - Empty FX card displays **`+ ADD FX`** (`15 px`); tap opens `FxPickerSheet` bound to `Rxx·Tyy·FXn`.
    - Populated FX card displays FX short name (`15 px`), source badge (`STK|STD|CLAP`, `13 px`), and green/grey `ON/BYP` top status strip (`4 px`).
  - **Rotary Focus:** Turning `Selector` steps the `2 px` high-contrast focus frame across `[SRC] -> [ADSR] -> [LFO] -> [FX1] -> [FX2] -> [FX3]`, immediately updating the Inspector Body below and binding `K1–K6` to that module's parameters.
  - **Drag-Reorder & Swap:** Touch-dragging any populated `FX1`/`FX2`/`FX3` card horizontally onto another FX slot displays a crisp `4 px` vertical drop bar and swaps/reorders slots with a `~10 ms` clickless crossfade (also accessible via `[< MOVE]` / `[MOVE >]` buttons for 1-tap resistive certainty).
- **Focused Module Inspector (`y = 184..415`, `h = 232 px`):**
  - **`SRC (Sample)`:** Interactive waveform (`h = 140 px`) with draggable `S / L / E` markers + bottom `44 px` bar **`[TRIM] [NORM] [REV] [SET SLICE] [SET SCALE]`** + `K1–K6` (`START`, `END`, `LOOP`, `TUNE`, `FINE`, `LEVEL`).
  - **`SRC (CLAP)`:** Plugin card (`Name`, `Vendor`, `CPU%`), `[< PRESET >]` switcher (`44 px` tall), `[CHANGE PLUGIN]` button, and embedded `org.sixteen.screen/2` (fallback `/1`) viewport (`760×160 px`) when exported by plugin; `K1–K6` bind to `clap.remote-controls` pages.
  - **`SRC (MIDI / Thru)`:** MIDI Channel (`1..16`), Port (`DIN|USB|BOTH`), Bank/Program, CC 1/2 assignment — or Thru stereo/mono input bus + monitor level.
  - **`ADSR`:** Live Attack/Hold/Decay/Sustain/Release curve plot + Mode pills (`[1-SHOT] [GATE] [LOOP]`); `K1–K6` bind to `ATK`, `HOLD`, `DEC`, `SUS`, `REL`, `CURVE`.
  - **`LFO`:** Live waveform preview + `[SYNC: FREE|BEAT]` + Target chips (`[PITCH] [AMP] [PAN] [FX1] [FX2] [FX3]`); `K1–K6` bind to `WAVE`, `RATE`, `DEPTH`, `PHASE`, `DELAY`, `TARGET`.
  - **`FX1` / `FX2` / `FX3`:**
    - Top `44 px` Slot Action Bar: **`[ON / BYP]`** (`104×40 px`) | **`[CHANGE FX]`** (`120×40 px` -> opens `FxPickerSheet`) | **`[< SWAP]`** (`96×40 px`) | **`[SWAP >]`** (`96×40 px`) | **`[REMOVE]`** (`104×40 px`) | CPU badge (`13 px`).
    - Bottom `184 px` Live FX Visualizer: EQ curve + 32-bin FFT, Compressor transfer + GR meter, Delay tap grid, Reverb decay, Filter curve, or CLAP FX screen/param grid. `K1–K6` bind directly to the focused FX slot's parameters (paged via Footer `PAGE 1/N`).

### 7.3 Unified `FxPickerSheet` (Sole FX Picker App-Wide)
Anchored strictly below the `52 px` Global Header (`y = 52..415`, `h = 364 px`, `w = 800 px`). Used identically by Track `FX1..3`, Rack `FX1..3`, Send A `FX1..3`, Send B `FX1..3`, and Master `FX1..4`:

- **Target Breadcrumb & Slot Action Bar (`y = 52..99`, `h = 48 px`):**
  - Left (`x = 4..487`): Explicit immutable target breadcrumb in `15 px` bold, e.g.:
    - `FX PICKER · R02·T04·FX2`
    - `FX PICKER · R02·RACK·FX1`
    - `FX PICKER · SEND A·FX1`
    - `FX PICKER · SEND B·FX2`
    - `FX PICKER · MASTER·FX3`
  - Right (`x = 492..795`): **`[BYPASS]`** (`96×40 px`, toggles bypass on currently loaded slot), **`[REMOVE]`** (`96×40 px`, clears slot & closes), **`[CLOSE ✕]`** (`100×40 px`, cancels without change).
- **Source Scope Tabs (`y = 100..147`, `h = 48 px`):**
  - `4` rigid tabs (`120×40 px` each): **`[ALL]`** | **`[STOCK]`** | **`[STUDIO]`** | **`[PLUGIN]`** (surfaces `armhf` CLAP FX inline alongside built-in DSP; `[PLUGIN]` displays verified count e.g. `PLUGIN (14)`).
  - Right (`x = 504..795`): Current slot status badge (`CURRENT: STUDIO EQ` or `CURRENT: EMPTY`) + `[LOAD]` primary commit button (`108×40 px`).
- **Category Filter Chips (`y = 148..191`, `h = 44 px`):**
  - Horizontal single-tap chips (`>= 68×40 px` each, scrollable via `<`/`>` `44×40 px` buttons): **`[ALL]`**, **`[FILTER]`**, **`[DYN]`**, **`[EQ]`**, **`[DELAY]`**, **`[REVERB]`**, **`[MOD]`**, **`[DRIVE]`**, **`[UTIL]`**.
- **2-Column FX Catalog Grid (`y = 192..415`, `h = 224 px`):**
  - Left/Center (`x = 4..743`): `2` columns × `4` visible rows (`366×52 px` cards, `4 px` gaps). Each card renders: FX Name (`15 px` bold), Source badge (`STK | STD | CLAP`, `13 px`), Category badge (`13 px`), CPU weight (`L | M | H`, `13 px`), and loaded checkmark if active in target slot.
  - Right (`x = 748..795`, `w = 48 px`): Dedicated touch Page-Up (`48×68 px`), scrollbar indicator, Page-Down (`48×68 px`).
  - **Commit Semantics:** 1st tap highlights card (`Selector` scrolls highlight); `[LOAD]`, `SelectorPush`, or 2nd tap on highlighted card instantiates the FX into the target slot with clickless `~10 ms` swap and closes `FxPickerSheet` cleanly back to the exact caller tab/scroll position.

### 7.4 Unified `SampleBrowser` (Live Kit-Build)
Anchored strictly below the `52 px` Global Header (`y = 52..415`, `h = 364 px`, `w = 800 px`):

- **Immutable `SoundTarget` & Top Control Bar (`y = 52..99`, `h = 48 px`):**
  - Left (`x = 4..263`): Highlighted target badge **`TARGET: R02 · T04 KICK`** (`260×40 px`, color-matched to `SoundTarget.track`, `15 px` bold).
  - Center (`x = 268..599`): Storage root tabs **`[eMMC]`** (`76×40`), **`[USB]`** (`68×40`), **`[RECENTS]`** (`92×40`), **`[AUTO: ON|OFF]`** (`88×40`).
  - Right (`x = 604..795`): **`[LOAD]`** (`96×40 px`, primary accent) + **`[DONE]`** (`92×40 px`, closes browser).
- **Live Kit-Build Hardware Integration (Zero Browser Close):**
  - Pressing physical **`PAD 1..16`** immediately updates `SoundTarget.track = T01..T16`, updates the `TARGET:` badge and Global Header Track Pill, **AND auditions Track `T` live** (velocity-sensitive) **without closing `SampleBrowser`**.
  - Holding **`HOLD SCENE + Pad R`** immediately updates `SoundTarget.rack = R01..R16` without closing `SampleBrowser`.
  - Pressing `SelectorPush` or tapping **`[LOAD]`** commits the highlighted `.wav`/`.aif`/`.flac` sample into `SoundTarget { rack, track }` (non-blocking background decode + lock-free swap) and **keeps `SampleBrowser` open** for rapid 16-pad kit construction while the sequencer keeps playing.
- **2-Pane Browser & Live Preview Deck (`y = 100..415`, `h = 316 px`):**
  - **Left Folder Pane (`x = 4..243`, `w = 240 px`, `y = 100..363`):** `[⬆ UP FOLDER]` (`232×44 px`) + scrollable folder rows (`232×48 px`, `15 px` names).
  - **Right File List (`x = 248..743`, `w = 496 px`, `y = 100..363`):** Scrollable audio file rows (`496×52 px`, `5` visible rows) displaying filename (`15 px`), duration (`0.42s`), format (`44.1k 24b ST`, `13 px`), and auditioning play icon.
  - **Right Scroll Rail (`x = 748..795`, `w = 48 px`, `y = 100..363`):** Page-Up (`48×64 px`), thumb track, Page-Down (`48×64 px`).
  - **Bottom Preview Strip (`y = 368..411`, `h = 44 px`, `w = 792 px`):** Live mini waveform of highlighted file + **`[▶ PLAY]`** (`84×40 px`) audition button + cue/gain readout.
- **Default `K1–K6` Mapping:** `PREVIEW VOL`, `PITCH AUDITION`, `FILTER`, `ROOT`, `SORT (NAME|DATE|LEN)`, `TYPE FILTER (ALL|1-SHOT|LOOP)`.

### 7.5 Mixer (`[MIX]` / `SHIFT + SCENE`)
- **Top Layer & Bank Bar (`y = 52..99`, `h = 48 px`):**
  - Left FolderTabs: **`[RACKS 1-16]`** (`136×44 px`) | **`[R02 · TRACKS]`** (`144×44 px`) (`HOLD SCENE + Pad R` hot-swaps `[Rxx · TRACKS]` live to Rack `R`).
  - Center Bank Selector: **`[1-8+BUS]`** (`96×44 px`) | **`[9-16+BUS]`** (`96×44 px`) | **`[ALL 16]`** (`76×44 px`).
  - Right Direct Shortcuts: **`[OUTPUTS]`** (`92×44 px` -> opens `16×10` 1-tap Output Patchbay sub-view) | **`[FX]`** (`64×44 px` -> opens Global FX Matrix).
- **Channel Strip Deck (`y = 100..415`, `h = 316 px`):**
  - **`1-8+BUS` / `9-16+BUS` View (Default Precision Mixing):**
    - `8` Channel Strips (`68×308 px` each = `544 px`) + `8 px` divider + `3` Global Bus Return Strips **`SND A`**, **`SND B`**, **`MST`** (`76×308 px` each = `228 px`) + `20 px` margins = `800 px`.
    - Each strip displays: Top `24 px` `Peak dB` numeric hold (`18 px` when selected, `13 px` peers), `220 px` stereo VU bars with **superimposed direct-over-VU draggable horizontal fader cap** (`0..127`), passive `M`/`S` micro-badges (`MUTE + Pad` / `Hold MUTE + Pad`), pan mini-bar, and bottom `44 px` channel footer (`R01..R08` or `T01..T08` / `SND A` / `SND B` / `MST`).
  - **`ALL 16` View (Full Live Overview):**
    - All `16` Channel Strips (`48×308 px` each = `768 px`, strictly `>= 44 px` touch-draggable!) + `24 px` passive Master Stereo VU column (`x = 772..795`).
  - **Frame-Only Selection:** Selected strip retains neutral interior background and is framed solely by a `2 px` high-contrast accent border.
- **Default `K1–K6` Mapping:** `LEVEL`, `PAN`, `SEND A`, `SEND B`, `OUTPUT ROUTE`, `HP CUE`.

### 7.6 FX & Global Buses (`[FX]` in Global Header)
- **Top Scope Tabs (`y = 52..99`, `h = 48 px`):**
  - **`[R02 TRACKS]`** (`148×44`) | **`[RACKS 1-16]`** (`148×44`) | **`[SEND A/B & MST]`** (`180×44`) | **`[PROPHET-6 AFS]`** (`172×44`).
- **Tab Bodies (`y = 100..415`, `h = 316 px`):**
  - **`Rxx TRACKS`:** Scrollable list of `T01..T16` (`48 px` rows, `6` visible rows) × `3` FX slot buttons (`188×44 px` each). Tap empty `+` opens `FxPickerSheet`; tap populated opens Track View focused on that FX slot.
  - **`RACKS 1-16`:** Dense scrollable `2`-page (`R1–8` / `R9–16`) matrix of `8` Racks × `3` Rack FX slots (`200×44 px` buttons) — zero sub-`44 px` cells.
  - **`SEND A/B & MST`:** `3` horizontal bus rows (`SEND A [FX1][FX2][FX3]`, `SEND B [FX1][FX2][FX3]`, `MASTER [FX1][FX2][FX3][FX4] + LIMITER`) with stereo live meters and `1`-tap slot pickers (`>= 128×56 px` each).
  - **`PROPHET-6 AFS`:** Exclusive owner selector (`[NONE] [MASTER] [ACTIVE RACK] [ACTIVE TRACK]`, `>= 140×48 px`), live LP/HP/Res/Drive readout, `DAC7811` calibration status, and `180°` phase/gain telemetry (`ERR-11` pin `133 = 0` status badge).

### 7.7 Sequencer (`PATTERN` Key)
- **Normal Top Strip (`y = 52..99`, `h = 48 px`):**
  - **`[P01]`** (`64×44`), `BAR` tabs **`[1][2][3][4]`** (`4 × 48×44`), **`[LEN: 16]`** (`96×44`, activates Length/Polymeter mode), **`[DIV: 1/16]`** (`104×44`), **`[SWING: 50%]`** (`108×44`), **`[MOTION]`** (`96×44`).
- **Length / Polymeter Banner (`SHIFT + PATTERN`, replaces `y = 52..99` with high-contrast amber bar):**
  - Displays `POLYMETER · R02·T04 · LEN: 16/64 (1/16)` + **`[SCOPE: TRK|RACK|ALL]`** (`136×40 px`) + **`[DONE]`** (`84×40 px`). Pressing `STEP 1..16` sets exact end-step within active bar (`1..64` polymeter); `BAR 1..4` switches bar.
- **`HOLD PATTERN` Scope Overlay Banner (`y = 52..99` while physical `PATTERN` is held):**
  - Displays `PATTERN SELECT · STEP 1..16 = P01..P16` + high-contrast **`[SCOPE: ALL | RACK | TRK]`** (`220×40 px`, tap or turn `Selector` to switch scope live).
- **Main Step Grid (`y = 100..307`, `h = 208 px`):**
  - `2` rows × `8` columns (`Steps 1..8` top, `Steps 9..16` bottom, grouped `4+4` with `8 px` center gap).
  - Each step tile = **`94×96 px`** showing step index (`15 px`), active trigger glow, velocity bar fill, P-lock amber badge, probability `%` (`13 px`), and live playhead border.
- **Bottom Parameter / Motion Lane (`y = 312..411`, `h = 100 px`):**
  - Left lane selector (`[VEL | PROB | MICRO | MOTION]`, `104×92 px`); Right `16`-bar touch-drawable histogram (`684×92 px`, single-finger swipe draws values across steps `1..16`).

### 7.8 Arranger / Song Mode (`[SONG]` in Global Header)
- **Top Control Bar (`y = 52..99`, `h = 48 px`):**
  - **`[SONG: OFF|ON]`** (`128×44 px`), **`[+ ROW]`** (`88×44`), **`[DUP]`** (`72×44`), **`[DEL]`** (`72×44`), **`[FOLLOW]`** (`96×44`), live status `ROW 03/12 · REP 2/4` (`15 px`).
- **Left Song Row List (`x = 4..435`, `w = 432 px`, `y = 100..415`):**
  - `6` visible rows (`432×50 px` each, `Selector` scrolls). Each row displays: Row `#`, Row Name (`15 px`), `4×4` micro-pip preview of active Racks, Repeat count (`×4`), optional BPM (`128.0`), and live playback progress bar.
- **Right Visual `4×4` Rack Mask Pad Picker (`x = 440..795`, `w = 356 px`, `y = 100..415`):**
  - **Zero raw `uint16` hex/decimal masks anywhere (`INV-V3-11`).**
  - `4×4` grid of **`85×58 px`** Rack tiles (`R01..R16` in hardware pad order, `4 px` gaps -> `4×85 + 3×4 = 352 px`, `4×58 + 3×4 = 244 px`, `y = 104..347`).
  - Tap any tile `R01..R16` toggles that Rack ON/OFF for the selected Arranger row (Rack color fill = ON; dark slate = OFF). Active tiles display their assigned pattern badge (`P01..P16`, `13 px`).
  - Bottom Row Parameter Strip (`y = 356..411`, `h = 56 px`): **`[PAT: P01]`** (`104×48 px` for focused Rack tile), **`[REP: ×4]`** (`96×48 px`), **`[BPM: PROJ]`** (`120×48 px`).
- **Default `K1–K6` Mapping:** `ROW SELECT`, `RACK PATTERN`, `REPEATS`, `BPM OVERRIDE`, `ROW MOVE`, `QUANTIZE`.

### 7.9 Sampling (`[SAMPLE]` from Track View)
- **Top Bar (`y = 52..99`, `h = 48 px`):**
  - Mode tabs: **`[LIVE RECORD]`** (`136×44`) | **`[WAVE EDIT]`** (`128×44`) | **`[RESAMPLE]`** (`120×44`) + Input selector **`[LINE IN | USB | MAIN | R02]`** (`148×44`) + Target pill `R02·T04`.
- **`LIVE RECORD` / `RESAMPLE` Body (`y = 100..415`):**
  - Live stereo input VU meter + real-time scrolling waveform (`y = 100..303`, `h = 204 px`).
  - Bottom `108 px` control deck (`2` rows of `48 px` buttons): **`[● ARM / REC]`** (`148×48`), **`[■ STOP]`** (`108×48`), **`[MON: ON|OFF]`** (`128×48`), **`[THRESH: -24dB]`** (`148×48`), **`[LEN: 1B|2B|4B|FREE]`** (`168×48`); post-take reveals **`[KEEP TO T04]`** & **`[DISCARD]`**.
- **`WAVE EDIT` Body (`y = 100..415`):**
  - Stock-parity edit strip (`y = 100..147`, `h = 48 px`): **`[TRIM]`**, **`[NORM]`**, **`[FADE IN]`**, **`[FADE OUT]`**, **`[REV]`**, **`[SAVE WAV]`** (`6 × 126×44 px`, all undoable via `SHIFT + BACK`).
  - Main waveform editor (`y = 152..359`, `h = 208 px`) with draggable `S`/`L`/`E` markers + right `44 px` Zoom Gauge (`Selector` H-zoom, `SHIFT + Selector` V-zoom).
  - Compact Overview Strip (`y = 364..411`, `h = 48 px`) for 1-tap viewport jump.

### 7.10 Utility & 5-Point Touch Calibration (`[⚙]` / `SHIFT + HOME`)
- **2-Pane Layout (`y = 52..415`, `h = 364 px`):**
  - **Left Category Rail (`x = 4..203`, `w = 200 px`):** `7` tabs (`196×48 px` each): `AUDIO`, `DISPLAY`, `TOUCH CAL`, `MIDI & SYNC`, `STORAGE & USB`, `PLUGINS (CLAP)`, `SYSTEM & POWER`.
  - **Right Detail Pane (`x = 208..795`, `w = 588 px`):**
    - **`AUDIO`:** Buffer size (`[64] [128] [256]` frames @ `44.1 kHz`, default `64×2`/`64×4` RT baseline or `128×3` conservative), Analog Limiter (`[ON|OFF]`), Headphone Cue Mix, Prophet-6 DSF health/ping check.
    - **`DISPLAY`:** Backlight (`[1][2][3][4][5]` -> `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`), LED Dimmer (`[1][2][3][4]`), Header Telemetry (`[OFF|DSP|CPU]`).
    - **`TOUCH CAL`:** **`[START 5-POINT CALIBRATION]`** (`280×52 px`) launches fullscreen 5-crosshair `DSX1128` affine capture (rejects singular matrix `|det| < 1e-6`, offers live accuracy test pad, `[SAVE]` / `[RESET DEFAULT]`).
    - **`MIDI & SYNC`:** Clock Source (`[INT|DIN|USB]`), Transport Tx/Rx, DIN MIDI THRU (`GPIO1_IO05` `MIDI_PASS` `[ON|OFF]`), USB MIDI routing.
    - **`STORAGE & USB`:** eMMC free space gauge (warning & RO guard `< 256 MiB`), USB-A status + **`[SAFE EJECT USB]`**, Project Manager (`[NEW]`, `[OPEN]`, `[SAVE AS]`, `[IMPORT .sixteen v1]`, `[IMPORT/EXPORT .prj]`).
    - **`PLUGINS (CLAP)`:** Shared `Plugins/` inventory (Instruments & FX), quarantined plugins with ABI/crash reason, **`[RESCAN PLUGINS]`**.
    - **`SYSTEM & POWER`:** Build/Kernel/Contract versions (`SP16:LIVE v3`, `6.12.120-sp16`, `BOOT-CONTRACT v0.2`), SoC temperature (`imx_thermal` w/ `6.12` offset awareness), **`[RETURN TO SP16BOOT]`**, **`[SAFE POWER OFF]`**.

---

## 8. Data, Compatibility & `armhf` CLAP Plugin Contract

### 8.1 Canonical `.sixteen` CBOR v2 Format (`schema_version = 2`)
First-class `16×16×16` directory bundle (`<name>.sixteen/`):
- `manifest.cbor`: `{ magic: "SP16V3", schema_version: 2, bundle_uuid, created_utc, modified_utc, app_version, launch_mode_default, chunks: Vec<{ path, bytes, crc32c }>, sha256_tree }`.
- `project.cbor`: Global `ProjectSettings`, `GlobalSendA[3]`, `GlobalSendB[3]`, `MasterBus[4]`, `AfsOwner`, `Arrangement`, `active_pattern[16][16]`, `active_rack`, `active_track`.
- **`scene-01.cbor .. scene-16.cbor`:** Canonical per-Rack CBOR documents containing `RackBus`, `RackFxChain[3]`, `Tracks[16]` (`TrackMeta`, `TrackSource`, `AmpEnv`, `Lfo`, `TrackFxChain[3]`, `Patterns[16]`). (`rack-01.cbor..rack-16.cbor` are **banned** and rejected with `SchemaConflict`.)
- `samples/`: Content-addressed audio blobs (`<sha256_prefix>_<sanitized_name>.wav`) deduplicated across all 256 Tracks.
- `plugins/`: Opaque CLAP `clap.state` binary blobs keyed by `(scope, rack, track, slot, plugin_id)`.
- `source/`: Optional project import/provenance metadata.
- **FAT32 `6`-Phase `B.commit` WAL (`INV-V3-16`):** Pre-read `recover()` executes BEFORE any `carry_over()`, writes `.tmp -> fsync(file+dir) -> B.new -> B.bak -> B -> clean`, preserves `B.orphan-*` on torn renames without freeing live clusters, and aborts prior to writing if eMMC free space `< 256 MiB`.

### 8.2 Legacy `.sixteen` CBOR v1 Migration Import (Read-Only, Milestone M2)
- Opens legacy `.sixteen` (`bundleSchema = 1`, `projectSchema = 1`, `sceneSchema = 1`) strictly **read-only** (never modifies original v1 bundle).
- Emits a migrated copy `<name>_v3.sixteen` (CBOR v2):
  - Maps `16` legacy Scenes -> `scene-01.cbor..scene-16.cbor` (flat stereo Rack Buses).
  - Maps legacy Track `FX1`/`FX2` -> `TrackFxChain[0]`/`[1]` (`FX3` initialized empty).
  - Maps legacy Send/Master FX -> Global `Send A FX1` / `Master FX1`.
  - Copies referenced samples (`samples/`) and CLAP plugin state blobs (`plugins/`) with full CRC-32C / SHA-256 verification and emits a concise import summary toast (`IMPORTED 16 RACKS · 0 ERRORS`).

### 8.3 Pioneer Stock `.prj` Import / Export (Milestone M3)
- **Import (`.prj` / `.scn` / `.tpkg`):** Maps `16` stock Scenes into `scene-01.cbor..scene-16.cbor` and preserves **`LaunchMode::Exclusive`** on imported Racks/Project so stock exclusive-scene performances behave 1:1 on load (while allowing non-destructive switching to `LaunchMode::Layered` at any time). Maps stock Sample/Thru/MIDI tracks, `16` Patterns, slices, scales, and WAV assets.
- **Export (`.prj`):** Exports selected Exclusive project (or single selected Rack mapped to Scene 1) to stock-compatible `.prj` + WAV files, presenting a deterministic pre-export summary modal listing any v3-only constructs omitted (`FX3`, CLAP plugins, concurrent Layered rows, polymeter > stock limits).

### 8.4 `armhf` CLAP Plugin Hosting (`clack-host` + Shared `Plugins/` Folder)
- **Host Crate:** `clack-host` (CLAP 1.2) compiled for `armv7-unknown-linux-gnueabihf` (`armhf`, VFPv3-D32 + NEON).
- **Discovery Path:** Scans `<usb_root>/Plugins/` first, then `/mnt/emmc/Plugins/` (deduplicated by `plugin_id` + version, USB overrides eMMC).
- **Supported Extensions:** `clap.audio-ports`, `clap.note-ports` (instruments), `clap.params`, `clap.remote-controls` (mapped `1:1` to `K1–K6` encoder pages), `clap.state`, `clap.preset-discovery`, `org.sixteen.screen/2` (with `/1` fallback).
- **Sealed `memfd` Preflight & Quarantine (`sp16-clap-probe`):** Every newly discovered or updated `.clap` is copied into a sealed `memfd_create` descriptor (zero TOCTOU), ELF32 `armhf`/VFPv3-D32 validated, and probed in an isolated child process (`RLIMIT_AS = 128 MiB`, `RLIMIT_CPU = 2 s`) before main-process `dlopen()`. Failing/wedged plugins enter `ManuallyDrop` quarantine charged to the `128 MiB` CLAP budget and surface in `Utility -> PLUGINS (CLAP)` without affecting live audio.

---

## 9. Performance, Memory, Thermal & Real-Time Audio SLAs

| Metric | Target SLA (Physical SP-16 on Mainline `6.12`) | Verification Gate |
| :--- | :--- | :--- |
| **Audio Latency & Jitter** | `44,100 Hz`, `64`-frame DSP blocks (`1,451.25 µs` budget; `64×2` SSI1 / `64×4` SSI2-3 baseline, `128×3`/`256×3` selectable), **`0 XRUNs`** under `>= 4` concurrent active Racks + Studio DSP + `1` CLAP plugin | 30-min physical SP-16 HIL soak + `p99` audio callback `< 70%` period |
| **Idle CPU Footprint (`S0`)** | Core 3 (Audio RT) `<= 1.5%`, Core 1 (DSP Worker) `<= 0.2%`, Core 0 (UI/Main) `<= 5.0%` | `perf stat` / `/proc/stat` telemetry on `6.12.120-sp16` |
| **UI Frame Rate & Input Latency** | Steady `59.5–60 FPS` (`<= 16.6 ms` frame time, Core 0 `<= 25%`); hardware pad/button -> audio latency `< 6 ms`; touch -> visual feedback `< 20 ms` | Frame-time histogram + oscilloscope/panel timestamp test |
| **Memory Budget (`1 GiB` DDR3, `0` Swap)** | Base empty project RSS `<= 45 MiB`; App Hard Ceiling **`<= 832 MiB`** (`448 MiB` SamplePool + `128 MiB` CLAP + `64 MiB` Undo + `64 MiB` FX + `64 MiB` Import + `32 MiB` UI + `32 MiB` Core) + `192 MiB` OS/DRM/Mesa/OOM reserve = `1,024 MiB` | `VmRSS` soak + synthetic 16-Rack stress & OOM fuzz fixture |
| **RT Audio Heap & Lock Discipline** | **`0`** heap allocations, **`0`** mutex acquisitions, **`0`** disk I/O, **`<= 7`** syscalls/block on Core 3 RT callback | Custom `rt-audit` global allocator tripwire in `cfg(test)` & CI |
| **Cold Boot to Sound** | `<= 6.0 s` from `sp16boot` handover to interactive Home/Perform UI (background DHCP non-blocking) | `sp16-app-init.sh` timestamp telemetry on physical SP-16 |
| **Thermal Envelope** | Continuous 60-min live set soak at `996 MHz` (`1.25 V` LDO-bypass) with `0` thermal trips (`< 65 °C` mainline warning / `< 75 °C` throttle) and `0 XRUNs` | `imx_thermal` `temp1_input` log during HIL soak |

---

## 10. Milestones (`M0`–`M3`) & 18 Measurable End-to-End User Workflows (`WF-01` .. `WF-18`)

### 10.1 Milestone Roadmap
- **`M0` — Foundation, `BOOT-CONTRACT v0.2` & Silent Vertical Slice:** Cargo workspace (`labestiaroot/sp16live`), `sp16-hal` `6.12` FFI bindings, `BOOT-CONTRACT v0.2` bundle (`apps/sp16live/app.ini`, `launch.sh`, Bookworm `armhf` libs, `share/alsa/alsa.conf`), `sp16-render` (`etnaviv` + `sp16-sim`), Persistent `52 / 364 / 64` Chrome, `DSX1128` 5-point Touch Cal, and 1-hand Input Router.
- **`M1` — Core `16×16×16` Engine & Live Performance MVP:** `sp16-neon` C11 + `sp16-dsp`, lock-free `16×16` audio/sequencer engine (`64` voices, Muted-Rack Zero-Cost Gate, Choke isolation, `3`-scope Pattern Launch, Arm Mute Latch), Core 3 `audio-rt` + Triple-SSI ALSA (`RED-09`), Core 2 Panel/Strip/DAC7811 SPI, Home/Perform, Track View (`3` independent FX slots + stock FX), unified `FxPickerSheet`, unified Live Kit-Build `SampleBrowser`, Mixer (`[RACKS 1-16]` / `[Rxx · TRACKS]`), Sequencer + Length/Polymeter, and `.sixteen` CBOR v2 `AtomicFs`.
- **`M2` — Pro Studio DSP, `armhf` CLAP, Arranger, Sampling & v1 Migration:** Studio DSP suite (EQ+FFT, Comp+Sidechain DAG, MultiDelay, MultiReverb, Saturator), `clack-host` (`armhf` `Plugins/` sealed-`memfd` + out-of-process probe + inline CLAP Instruments & FX), Arranger visual `4×4` Rack Mask, Live Sampling/Wave Edit/Resample, Prophet-6 AFS exclusive arbitration, Global Undo / `SHIFT + SelectorPush` Context Action Sheet, Pro DJ Link UDP, and read-only `.sixteen` v1 migration import.
- **`M3` — Pioneer `.prj` Interop & Stage Certification:** Bidirectional Pioneer stock `.prj` import (`LaunchMode::Exclusive` preserved) and export with compatibility report, USB-B `S1R72V27` UAC2/MIDI & DIN MIDI sync certification, 2-hour physical SP-16 multi-rack soak (`0 XRUNs`), and `100%` `WF-01..WF-18` + `L4` mutation pass.

### 10.2 18 Measurable End-to-End User Workflows (`WF-01` .. `WF-18`)

| ID | Milestone | Workflow Name | Deterministic Trigger & Steps | Measurable Acceptance Criteria |
| :--- | :---: | :--- | :--- | :--- |
| **`WF-01`** | **`M0`** | **Zero-Flash Boot & Clean `sp16boot` Round-Trip** | Select `SP16:LIVE v3` in `sp16boot` -> boot into Home/Perform -> hold `POWER >= 1.5 s` -> tap `[RETURN TO SP16BOOT]`. | Boot to interactive `800×480` Home `<= 6.0 s`; `0` writes to `/dev/mtd*`/`/dev/ubi*`; `/run/sp16-next = menu`; `RED-09` slave-first ALSA close; clean return to `sp16boot` (`25–39 s`) without power cycle. |
| **`WF-02`** | **`M0`** | **5-Point `DSX1128` Resistive Touch Calibration** | Press `SHIFT + HOME` -> tap `TOUCH CAL` -> tap `[START 5-POINT CALIBRATION]` -> touch `5` targets -> test crosshair -> `[SAVE]`. | Affine matrix `\|det\| >= 1e-6` persisted to `config/sp16live.cbor`; singular input rejected cleanly; touch accuracy `<= 4 px` error across all corners; `BACK` aborts cleanly without corrupting prior calibration. |
| **`WF-03`** | **`M0`** | **1-Hand Persistent Chrome & Modifier Constitution** | Navigate `[PERF] -> [TRK] -> [MIX] -> [FX] -> [SONG] -> [⚙]`; test `HOME` tap, `SHIFT + HOME`, `SHIFT + Tap K1..K6`. | `52 px` Global Header visible on `100%` of screens (`0` hidden frames); `HOME` returns to Home in `<= 1` frame (`0 ms` timer wait); `SHIFT + Tap K-col` resets exact bound parameter to default; `0` 3-finger chords registered. |
| **`WF-04`** | **`M1`** | **16×16 Concurrent Multi-Rack Phase-Locked Playback** | Populate `R01` (Drums), `R02` (Bass), `R03` (Lead), `R04` (Pads) -> press `PLAY` -> jump across Racks via `HOLD SCENE + Pad 1..4` and edit Track View. | All `4` Racks run sample-accurately phase-locked (`0` sample drift over `60 s`); switching Rack/Screen causes `0` audio dropouts and `0 XRUNs`; Header updates `[■ Rxx]` & `▶R01` badge accurately. |
| **`WF-05`** | **`M1`** | **Muted-Rack Zero-Cost Gate & Beat-Accurate Unmute** | Mute `R03` via `MUTE` mode -> wait `4` audio blocks past `-90 dBFS` -> observe DSP drop -> unmute `R03` on Beat `1`. | `R03` clears `active_racks_mask` bit (`0%` voice/FX CPU while muted); on unmute, `R03` enters on exact master PPQ beat (`0` phase offset, clickless fade-in). |
| **`WF-06`** | **`M1`** | **Live Kit-Build in Unified `SampleBrowser`** | Open `Track View` -> tap `[BROWSE]` (`SoundTarget = R02·T01`) -> load kick -> press `PAD 2` -> scroll & load snare -> press `PAD 3` -> load hat -> tap `[DONE]`. | `SampleBrowser` stays anchored below `52 px` Header and **never closes** on `PAD 1..16` or `[LOAD]`; each Pad switches `SoundTarget.track` and auditions live; `16`-pad kit build completes while transport plays with `0 XRUNs`. |
| **`WF-07`** | **`M1`** | **Silent Track Select on Live Stage** | During active playback, press `HOLD TRACK + Pad 7` (momentary) and test `TRACK` Tap toggle (Silent Track Pad Mode) + tap `Pad 8`. | Active Track updates to `T07` / `T08` in Header & Track View with **`0` note-on triggers** emitted to Audio Engine; releasing `TRACK` hold restores previous Pad Mode immediately. |
| **`WF-08`** | **`M1`** | **Track View `3` Independent FX Slots, Rotary Focus & Drag-Reorder** | Open `SHIFT + TRACK` -> turn `Selector` across `[SRC]->[ADSR]->[LFO]->[FX1]->[FX2]->[FX3]` -> load `3` FX via `FxPickerSheet` -> toggle `FX2` bypass -> drag `FX3` onto `FX1` slot. | `Selector` focuses all `6` chain nodes and updates `K1–K6`; all `3` FX slots operate independently; drag-reorder swaps audio graph order with `~10 ms` clickless crossfade and `0` RT allocations. |
| **`WF-09`** | **`M1`** | **Unified `FxPickerSheet` Across Track, Send & Master** | Open `FxPickerSheet` from `R02·T04·FX2`, `SEND A·FX1`, and `MASTER·FX3`; filter `[STOCK]`/`[STUDIO]`/`[PLUGIN]` + category chips; test `[BYPASS]` & `[REMOVE]`. | Exact target breadcrumb renders in every invocation; `[BYPASS]` and `[REMOVE]` mutate only the bound slot; cancelling returns to exact caller screen/tab without state corruption. |
| **`WF-10`** | **`M1`** | **3-Scope Quantized Pattern Launch & Length/Polymeter Banner** | Hold `PATTERN` -> verify visible `SCOPE: ALL\|RACK\|TRK` -> cycle to `RACK` + press `Step 3`; press `SHIFT + PATTERN` -> set `T04` end-step to `12` (`12/16` polymeter). | `R02` switches all `16` Tracks to `P03` sample-accurately on next bar while `R01` stays on `P01`; `SHIFT + PATTERN` displays amber banner; `T04` loops `12` steps against `16`-step peers cleanly. |
| **`WF-11`** | **`M1`** | **Arm Mute Latch Atomic Drop & Solo Isolation** | Press `SHIFT + MUTE` (Arm Latch) -> tap `R01` (unmute) + `R02` (mute) + `R04` (unmute) -> commit on next bar boundary; test `HOLD MUTE + Pad 2` (Solo). | All `3` Rack mute transitions execute atomically inside the exact same audio block on bar boundary; Solo isolates `R02` cleanly and restores prior mute states on release. |
| **`WF-12`** | **`M1`** | **2-Level Mixer (`[RACKS 1-16]` & `[Rxx · TRACKS]`) + Atomic CBOR v2 Save** | Press `SHIFT + SCENE` -> drag `R01` fader over stereo VU -> switch to `[R02 · TRACKS]` via `HOLD SCENE + Pad 2` -> save `.sixteen` CBOR v2 -> reload project. | All touch targets `>= 44×40 px`; live `rackPeak` & `trackPeak` VUs update at `60 FPS`; `.sixteen` v2 (`scene-01..16.cbor`) commits atomically (`B.commit` WAL) and restores byte-identical project state; `< 256 MiB` free space aborts write safely. |
| **`WF-13`** | **`M2`** | **`armhf` CLAP Instrument & Inline CLAP FX Hosting + Quarantine** | Place valid `armhf` `.clap` + malformed/crashing `.clap` in `<usb>/Plugins/` -> rescan in `Utility -> PLUGINS` -> load CLAP Instrument on `T05` and CLAP FX via `FxPickerSheet [PLUGIN]` on `FX2`. | Valid plugin passes sealed-`memfd` + out-of-process probe, maps `clap.remote-controls` to `K1–K6`, saves/restores opaque `clap.state`; crashing plugin enters `ManuallyDrop` quarantine with zero audio interruption; removing `.clap` preserves state as bypassed placeholder. |
| **`WF-14`** | **`M2`** | **Arranger Visual `4×4` Rack Mask Song Playback** | Tap `[SONG]` -> add `3` rows -> tap `4×4` Rack tiles to enable `{R01}` (Row 1), `{R01, R02}` (Row 2), `{R01, R02, R03}` (Row 3) with distinct `patternPerRack` -> enable `[SONG: ON]` + `PLAY`. | Zero raw `uint16` strings rendered anywhere; Arranger transitions automatically after configured `repeats`, unmuting/muting Racks phase-locked at exact assigned patterns. |
| **`WF-15`** | **`M2`** | **1-Hand Context Action Sheet (`SHIFT + SelectorPush`) & Global Undo (`SHIFT + BACK`)** | Focus `T04` -> press `SHIFT + SelectorPush` -> `COPY`, `PASTE` to `T05`, `DUP`, `CLEAR`, `RENAME` -> press `SHIFT + BACK` (`Undo`) -> `REDO` via Context Action Sheet. | Every action completes 1-handed (`<= 1` modifier); `SHIFT + BACK` reverts each mutation deterministically across `256` undo groups with toast confirmation and zero audio glitches. |
| **`WF-16`** | **`M2`** | **Live Sampling, Wave Edit, Prophet-6 AFS Arbitration & Panic** | Record `2`-bar loop from `LINE IN` -> `[TRIM]` + `[NORM]` -> engage Prophet-6 `ACTIVE` on `Master`, then attempt engage on `R02·T04` -> confirm `[MOVE HERE]` -> press `SHIFT + STOP` (Panic). | Sample captures cleanly to Track buffer (`0 XRUNs`); `AFS Busy` modal arbitrates exclusive owner with clickless `256`-sample handoff (`ERR-11` pin `133 = 0`); Panic silences all voices, FX tails, and MIDI channels within `1` audio block. |
| **`WF-17`** | **`M2`** | **Read-Only `.sixteen` v1 Migration Import & Sidechain Cycle Guard** | Import a legacy `.sixteen` CBOR v1 bundle via `Utility -> STORAGE` -> verify source v1 SHA-256 unchanged -> attempt cyclic sidechain (`R01 -> R02 -> R01`). | Source v1 bundle remains byte-identical on disk; migrated CBOR v2 copy loads all Racks, Tracks, `FX1`/`FX2`, and samples cleanly; cyclic sidechain is rejected deterministically with toast and intact audio graph. |
| **`WF-18`** | **`M3`** | **Pioneer `.prj` Bidirectional Interop, USB Safe Eject & 2-Hr HIL Soak** | Import stock `.prj` (verify `LaunchMode::Exclusive`) -> play & export `.prj` -> press `USB STOP` -> run 2-hour `4`-Rack + Studio DSP + CLAP soak on physical SP-16. | Imported `.prj` preserves `LaunchMode::Exclusive` semantics; `.prj` export emits compatibility report & valid stock files; `USB STOP` cleanly unmounts stick (`USB SAFE TO REMOVE`); 2-hour HIL soak completes with **`0 XRUNs`**, `RSS <= 832 MiB`, `<= 55 °C` mainline, and `sp16_safety_preflight` `100% PASS`. |

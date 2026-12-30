---
id: threat-model-and-hardware-safety-v3
title: "Frozen Threat Model, Hardware Survival Contract & Crash-Safety Architecture — SP16:LIVE v3 (Rust)"
status: accepted
wave: "Ola 0 (Inception & Spec-First)"
repository: "labestiaroot/sp16live"
license: "AGPL-3.0-only"
product: "SP16:LIVE v3 (clean-slate AGPL-3.0-only Rust 16×16 groovebox OS)"
kernel_target: "Mainline Linux 6.12 LTS (labestiaroot/newkernel BOOT-CONTRACT v0.2)"
hardware_target: "Pioneer DJ TORAIZ SP-16 (NXP MCIMX6Q5EYM10AD i.MX6Q, 4× Cortex-A9 @ 996 MHz, VFPv3-D32 + NEON, 1 GiB DDR3, 0 swap)"
author: "security-director (red-team-critic, Tier S)"
date: "2026-12-26"
clean_room_policy: "INV-FW-03"
ecosystem_naming: "SP16:LIVE | DriftOS | Ember16 (sp16-app)"
invariants_enforced:
  - ZERO-FLASH
  - H-05
  - ERR-11
  - ERR-12
  - INV-MS-BL
  - INV-MS-WDG
  - CDC-SPI-32
  - SPI-LED-CLAMP
  - DAC7811-CLAMP
  - RED-01
  - RED-02
  - RED-08
  - RED-09
  - INV-FW-03
  - P0-2-ATOMIC-FS
  - P0-3-SPAWN-RT
  - P0-7-CLAP-SANDBOX
  - FLAW-8-MEMORY-BUDGET
  - BOOT-CONTRACT-V0.2
---

# Frozen Threat Model, Hardware Survival Contract & Crash-Safety Architecture (`THREAT-MODEL-AND-HARDWARE-SAFETY-V3`)

> **Status:** `FROZEN — BINDING WAVE 0 SPECIFICATION` (veto-enforced by `security-director`)
> **Repository & Stack:** **`labestiaroot/sp16live`** (`/` = Rust workspace root, `AGPL-3.0-only`) — Clean-slate **Rust** `16×16` groovebox OS (**SP16:LIVE v3**) on **Mainline Linux 6.12 LTS ONLY** (`labestiaroot/newkernel`, `BOOT-CONTRACT v0.2`, Bookworm `armhf` bundle `apps/sp16live/`, `imx-drm` + `etnaviv` + Mesa `kmsro`, `spidev`, `gpiochip` `GPIO_V2`, ALSA `fsl_ssi` single-FIFO + patch `0006`). No dual-kernel `3.0.101` compatibility layer exists inside `sp16live`; stock-kernel apps boot directly from `sp16boot`.
> **Canonical Ecosystem:** **SP16:LIVE** (`labestiaroot/sp16live` / `labestiaroot/livesp16`), **DriftOS** (`hdslave/DriftOS`), and **Ember16 / sp16-app** (`Tristantinus/sp16-app`).
> **Clean-Room Policy (`INV-FW-03`):** Zero `dm-crypt` key filenames or key bytes, zero RFC 1918 private LAN IPs (use `${SP16_IP}` or RFC 3927 link-local `169.254.16.16/16`), zero host absolute paths (use `${WORKSPACE_ROOT}` / `${CARGO_TARGET_DIR}`), zero real MACs or OCOTP serials, zero deprecated legacy project names.
> **Sibling Frozen Specs:** [`PRD-SP16LIVE-V3-RUST.md`](./PRD-SP16LIVE-V3-RUST.md) · [`ADR-V3-ARCHITECTURE-AND-CRATES.md`](./ADR-V3-ARCHITECTURE-AND-CRATES.md) · [`SP16-HARDWARE-TRUTH-612.md`](./SP16-HARDWARE-TRUTH-612.md) · [`LEGACY-BUGHUNT-LESSONS.md`](./LEGACY-BUGHUNT-LESSONS.md)

---

## Executive Architecture & Trust Boundaries (`TB-1 .. TB-6`)

```mermaid
flowchart TB
    subgraph TB1["TB-1: Storage & Removable Media (Untrusted / Power-Cut Prone)"]
        FAT["/mnt/sp16 (FAT32 on /dev/mmcblk0p1 or USB-A OTG stick)\n.sixteen (manifest.cbor, project.cbor, scene-01..16.cbor), .prj, .flac, .wav, .preset, .midnam, .zss"]
        EMMC_RAW["FORBIDDEN FLASH/RAW BLOCK ZONE\n/dev/mtd*, /dev/ubi*, raw /dev/mmcblk0, boot0, boot1,\n/dev/subucom_spi0.0, /dev/ttymxc1, /dev/mem, /dev/watchdog (app-banned)"]
    end

    subgraph TB2["TB-2: External CLAP Plugins (Untrusted Native Code)"]
        PRE["ElfPreflight (armhf, VFPv3-D32, clap_entry, DT_NEEDED, O_NOFOLLOW)\n+ fd-pinned sealed memfd hash check (zero TOCTOU)"]
        QUAR["sp16-audio::clap (clack-host)\nManuallyDrop Quarantine + Watchdog Timeout\nKeepDenormalMode + NaN/Inf Scrub + Path Jail"]
    end

    subgraph TB3["TB-3: Host Network & MIDI / USB-B"]
        NET["eth0 (LAN8720A-CP 100Base-TX, IPv4-only, Core 0 SCHED_OTHER)\nPro DJ Link UDP 50000-50002 (STAGE_LOCK = 0 TCP admin ports)"]
        USB["USB-A OTG (0x02184000 host) + USB-B S1R72V27 (2b73:0015)\nMutual-Exclusion StorageLease (no raw mmcblk0 export)"]
    end

    subgraph TB4["TB-4: SP16:LIVE v3 Rust Process (RSS_MAX <= 832 MiB / 1 GiB DDR3, 0 swap)"]
        MEM["sp16-core::MemoryBudget (Atomic CAS Hard Caps)\nSample 448 | CLAP 128 | Undo 64 | FX 64 | Parse 64 | UI 32 | Core 32 MiB"]
        AFS["sp16-model::AtomicFs\n6-Phase B.commit WAL + fsync(file+dir)\nPre-Read Recover + Orphan Preserve"]
        RT["sp16-audio::rt::spawn_rt_thread() Sole Constructor\nCore 3 isolated: FPSCR.FZ|DN (0x03000000) + mlockall(MCL_CURRENT)\nsp16-neon NaN-Safe Clamp"]
        CG["sp16-app::hw::CrashGuard + panic=abort\nTX_HARD_MUTE_FRAME + DRM_IOCTL_DROP_MASTER\n/run/sp16-crash.log (< 64 KiB) + STDERR tail"]
    end

    subgraph TB5["TB-5: Mainline Linux 6.12 LTS Boot Contract v0.2 (PID 1 & Keeper)"]
        INIT["sp16-app-init.sh (PID 1)\n/run/sp16-next (menu | poweroff) | GOOD_SEC=10 -> k612.boots=0\nmake_readonly() -> sp16-wdog --flush -> SIGUSR1 (1 s WDOG1)"]
        WDOG["sp16-wdog (Sole /dev/watchdog Owner)\nPer-CPU SCHED_FIFO 99 Heartbeat (15 s stale) | No Magic 'V'\n60 s Deadline (SIGUSR2) | 1 s Timeout Reset (SIGUSR1)"]
    end

    subgraph TB6["TB-6: SP-16 Silicon Peripherals (6.12 Interfaces)"]
        SPI["Core 2: ECSPI1 CS1 spidev (Panel MCU, mode 1, 1.5 MHz, PIO, SPI_CS_WORD)\nXREADY2 Gate + LedLevel(0..74) + Dim(1..4) + TX[102] + TX[119]=0xAA"]
        DSF["gpiochip GPIO_V2 (SEL_xDSF_THRU=0, LMT_xOFF_ON, MIDI_PASS)\nCore 2: ECSPI5 CS0 spidev DAC7811 (0x1000|code, [4..3276], 50 ms slew)"]
        ALSA["Core 3/1: Triple-SSI Unlinked (hw:ak4458audio,0 / ak4452audio,0 & ,1)\nSlave-First Teardown (RED-09) + 0.5 / 2.1672 / 180 deg"]
        DRM["Core 0: imx-drm (card0) + etnaviv (GC2000/320/355) + pwm-backlight"]
    end

    FAT --> AFS --> MEM
    FAT --> PRE --> QUAR --> RT
    NET --> RT
    USB --> AFS
    TB4 --x|"HARD DENY"| EMMC_RAW
    RT --> ALSA
    RT --> DSF
    RT --> SPI
    RT --> DRM
    CG --> SPI
    CG --> DRM
    CG --> INIT
    INIT --> WDOG
```

---

## 1. SP-16 Silicon & Mainline Linux `6.12 LTS` Hardware Survival Invariants

All legacy `3.0.101` hazards are eliminated either architecturally (by moving to `6.12` interfaces) or by unbypassable Rust compile-time + runtime invariants inside `sp16-hal-sys` (`libsp16_hal.a` `linux612` backend) and `sp16-app::hw`. Application/engine crates (`sp16-core`, `sp16-dsp`, `sp16-seq`, `sp16-model`, `sp16-ui`) have zero direct access to `/dev/*`, `nix::ioctl_*`, `libc::open`, or `std::thread::spawn` on RT paths.

### 1.1 `ZERO-FLASH` Enforcement (Internal NAND, eMMC Boot Areas & Updater Buses)

1. **Unconditionally Forbidden Device Prefixes & Exact Paths:**
   - `/dev/mtd*` and `/dev/mtdblock*` (GPMI-NAND `MX30LF2G18AC-TI` `mtd0..mtd15`: U-Boot, env, dual kernels, rootfs, `pdj`, UBIFS, `reserve*`)
   - `/dev/ubi*` and `ubi*:*` mounts
   - Raw block device `/dev/mmcblk0` (whole eMMC `THGBMHG6C1LBAWL` including LBA `0..15` MBR/gap)
   - `/dev/mmcblk0boot0`, `/dev/mmcblk0boot1`, `/dev/mmcblk0rpmb`
   - `/dev/subucom_spi0.0` (ECSPI1 CS0 updater MCU `"ucom1"`; kept inactive by DTS `gpio-hog` on `6.12`)
   - `/dev/ttymxc1` (factory UART sync conflict)
   - `/dev/watchdog` (app-forbidden; owned **exclusively** by PID-1-spawned `/bin/sp16-wdog` under `BOOT-CONTRACT v0.2`)
   - `/dev/mem`, `/dev/kmem`, `/dev/port` (no raw MMIO poking from userspace — prevents `GPC PGC` `0x020DC260` external abort and gated SSI/GPU/VPU AXI bus hangs)
2. **Sole Authorized Persistent Storage Boundary:**
   - User files strictly inside the mounted FAT32 volume exported by `sp16-app-init.sh` (`$BOOTMENU_STICK`, residing under `/mnt/sp16` mounted from `/dev/mmcblk0p1` when `sp16_source=emmc`, or from the enumerated USB-A OTG partition `/dev/sdX1` when `sp16_source=usb`), plus volatile `tmpfs` under `/run` (for `sp16-next`, `sp16-crash.log`, IPC sockets).
3. **Compile-Time & Runtime Gate (`sp16_app::hw::path_guard::open_verified` / `sp16-hal`):**
   - Before every file/device open, canonicalize parent with `fs::canonicalize` / `realpath`, reject any symlink on target (`O_NOFOLLOW | O_CLOEXEC`), inspect `fstat()` `(major, minor)` and `st_mode`, and verify `st_rdev` does **not** belong to MTD (`90`, `31`), UBI (`240+` dynamic parsed from `/proc/devices`), or whole `mmcblk0` (`179:0`) / `boot0`/`boot1` (`179:8`, `179:16` or minor matching `partition==0`).
   - Honor `sp16-app-init.sh` boot check (`SP16_ZERO_FLASH_OK`): abort startup immediately if `/proc/mounts` shows any `mtd*`, `ubi*`, or `/dev/mmcblk0` mounted `rw`.
   - **Never** touch U-Boot env (`mtd2`) or write LBA `8` markers.
   - **Bootmenu USB-Stick Session Note:** On unplanned watchdog reset, the unit may select an unrelated plugged-in USB stick as the boot session. Never write diagnostic or test artifacts outside `$BOOTMENU_STICK`/`$HOME`.

### 1.2 Panel SPI (`spidev`) Safety, `LedLevel(u8)` & `newkernel` `BOOT-CONTRACT v0.2` Handoff

| Parameter | Binding `6.12 LTS` `spidev` Contract |
| :--- | :--- |
| **Bus / Node** | **ECSPI1 CS1** (`/dev/spidev0.1`, native `DISP0_DAT15` `ECSPI1_SS1` + `SPI_CS_WORD` kernel patch, **PIO mode only** — NEVER enable `dmas` on `ecspi1`, which causes `4..7` audio XRUNs per `30 s`). |
| **SPI Mode / Clock / BPW** | `SPI_MODE_1` (`CPOL=0, CPHA=1`), **`1,500,000 Hz` (`1.5 MHz`)**, **`32` bits per word**, `SPI_CS_WORD` asserted per 32-bit word. |
| **Word Endianness** | Userspace applies `u32::swap_bytes()` (`swab32`) on every 32-bit word in both TX and RX 128-byte buffers so wire bytes match plain protocol byte order. |
| **Cadence & Thread Placement** | `1` full-duplex `128`-byte exchange every **`3 ms` (`333 Hz`)**, pinned to **`Core 2` at `SCHED_FIFO 90`** (freeing Core 0 for UI/GLES2/Store/Net and keeping Core 3 `100%` isolated for `audio-rt`). **Zero unbounded busy loops** — every iteration MUST block/sleep (`>= 1 ms` minimum gap / `3 ms` cadence) so `sp16-wdog`'s per-CPU `SCHED_FIFO 99` heartbeat is never starved. *(Note: stock `3.0.101` pinned panel SPI to Core 0 `FIFO 98`; M1 HIL certifies Core 2 `FIFO 90` achieves `0` all-`00` blocks and `<= 1` bad CRC per `10,000` frames.)* |
| **`XREADY2` Handshake Gate** | Wait for `GPIO5_IO31` (`CSI0_DAT13`, `"Panel uCOM2 INT"`) toggle since last exchange via `gpiochip` `GPIO_V2` edge event / poll (`100 µs × 11` retries max = `1.1 ms`, then skip tick). **Prime with `1` initial exchange** at startup (line rests at `1`; waiting before first TX deadlocks by construction). Enforcing this gate eliminates `1.01 s × n` all-`0x00` MCU blackout blocks. |
| **Frame Integrity** | `RX[0] == 0x01`, `TX[0] == 0x02`, **CRC-16/X-25** (poly `0x8408` reflected) over bytes `[0..124]` stored little-endian at `[124..125]`. Invalid RX frames are dropped and counted (never decoded into phantom pad/POWER events). |
| **Power Button (`POWER`)** | **`RX[5]` bit `4` active-LOW**, debounced `>= 50 ms` (`>= 17` consecutive valid CRC frames after idle observed). **NEVER** read `RX[62]` (`HardMute` echo). |
| **Touchscreen (`DSX1128`)** | No I2C touch and no `/dev/input/ts0`. Big-endian 16-bit raw 10-bit readings at `RX[0x2C..0x2D]` (X, right-to-left) and `RX[0x2E..0x2F]` (Y, top-to-bottom). Idle reads small non-zero noise (~`4, 3`); require `4` steady consecutive frames (`12 ms`) inside calibrated box with `jumpMax = 48` and affine determinant `|det| >= 1e-6` (`940/72/87/866` default fallback). |
| **Touch Strip (`AD7147`)** | **ECSPI3 CS0** (`/dev/spidev2.0`, `SPI_MODE_3`, `1.5 MHz`, `32`-bit words, **one register per CS frame**: write `(0xE000 \| addr) << 16 \| data`, read `0xE400 \| addr`) on **Core 2 (`SCHED_FIFO 70`)**. **NEVER** send stock reset `0x40017006UL` (`CDC-SPI-32`, `2,000 ms` stall). Position = `(0x7F - b[0]) & 0x7F`, contact = `(b[1] >> 7) & 1`. Strip LEDs `1..8` live in Panel TX mono channels `15..22`. |

1. **Compile-Time + Runtime LED Safety (`LedLevel(u8)` & `DimLevel(u8)`):**
   ```rust
   /// Guaranteed in [0, 74] (0x00..=0x4A). Inner field is private to panel driver boundary.
   #[repr(transparent)]
   #[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
   pub struct LedLevel(u8);

   impl LedLevel {
       pub const MAX: u8 = 74; // 0x4A — physical LED overcurrent ceiling
       pub const OFF: Self = Self(0);
       #[inline]
       pub const fn new_clamped(v: u8) -> Self {
           Self(if v > Self::MAX { Self::MAX } else { v })
       }
       #[inline]
       pub const fn try_new(v: u8) -> Option<Self> {
           if v <= Self::MAX { Some(Self(v)) } else { None }
       }
       #[inline]
       pub const fn get(self) -> u8 { self.0 }
   }

   /// Guaranteed in [1, 4]. Inner field is private to panel driver boundary.
   #[repr(transparent)]
   #[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
   pub struct DimLevel(u8);

   impl DimLevel {
       pub const MIN: u8 = 1;
       pub const MAX: u8 = 4;
       #[inline]
       pub const fn new_clamped(v: u8) -> Self {
           Self(if v < 1 { 1 } else if v > 4 { 4 } else { v })
       }
       #[inline]
       pub const fn get(self) -> u8 { self.0 }
   }
   ```
   - `PanelTxFrame` accepts **only** `[LedLevel; 96]` for `TX[1..=96]`, `DimLevel` for `TX[110]`, fixes `TX[0] = 0x02`, fixes **`TX[119]` (`0x77`) = `0xAA`** sync marker, and recomputes CRC-16/X-25 at `[124..125]` inside `seal()`. Raw mutable byte-slice access to `TX[1..=96]`, `TX[102]`, `TX[103]`, `TX[110]`, `TX[119]`, or `TX[124..=125]` is **not exposed** outside `sp16-hal` / `sp16-app::hw::panel`.
   - `spidev` opened with `O_RDWR | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC`; every transfer is bounded via `poll()` timeout **`<= 5 ms`** (no indefinite blocking inside `spidev` driver wait).
2. **Hard-Mute `TX[102] = 1` & Standby `TX[103]` Separation:**
   - **Startup:** From tick 0 until Triple-SSI ALSA streams are open, prefilled, and verified running without `-EPIPE`, transmit valid CRC-signed all-dark frames with **`TX[102] = 1` (`0x66` bit 0, HardMute)**.
   - **Normal Shutdown / Crash / Return to Menu:** Immediately assert `TX[102] = 1`, zero `TX[1..=96]`, drain/stop Triple-SSI ALSA slave-first (`RED-09`), flush `AtomicFs` (`fsync` files + dirs), wait `>= 12 ms` (`Trap C` flush — at least 4 valid SPI exchanges) so M1 (`IC8005` `P7_5`) latches HardMute cleanly before closing `spidev`.
   - **`TX[103]` (`0x67` bit 0, Standby ACK = power rail cutoff):** **NEVER** assert `TX[103] = 1` inside normal crashes or `menu` returns. Assert `TX[103] = 1` **only** in the final `poweroff` path after `sync()` + `MS_REMOUNT | MS_RDONLY` verification, held `>= 12 ms` with `4 Hz` resend.
3. **`newkernel` `BOOT-CONTRACT v0.2` Handoff (`/run/sp16-next` & `sp16-wdog`):**
   - `sp16live` **never opens `/dev/watchdog`**. `/bin/sp16-wdog` (started by `/init` before PID 1 execs `sp16-app-init.sh`) is the **sole** holder (never writing `'V'`), running per-CPU `SCHED_FIFO 99` heartbeats (`--cpu-stale 15`).
   - Allowed `/run/sp16-next` values enforced by `sp16-bootlib.sh:sp16_valid_next()` (`<= 64` bytes, atomic `.tmp` + `rename`):
     - `menu` — clean return to `sp16boot` (`sp16-app-init.sh` writes `bootmenu.next = menu`, syncs, remounts `$MNT` `ro`, runs `sp16-wdog --flush $MNT_DEV`, sends `SIGUSR1` to `sp16-wdog` for `1 s` WDOG1 timeout reset, `sysrq b` `+3 s`, `reboot -f` `+3 s`; `25–39 s` measured round-trip).
     - `poweroff` — user pressed `POWER` (`RX[5] bit 4`); app asserts `TX[102] = 1`, saves state cleanly via `AtomicFs`, writes `/run/sp16-next = poweroff` atomically, closes files, and exits `rc = 0` so `sp16-app-init.sh` completes `make_readonly()` + `sp16-wdog --flush` before final cutoff / restart.
     - `<app-id>` matching `^[a-z0-9_-]{1,32}$` — chained bootmenu target.
   - **3-Strike Boot Safety (`k612.boots` & `bootfail`):** `sp16-app-init.sh` resets `k612.boots = 0` only after `GOOD_SEC = 10 s` healthy runtime. Rapid crashes within `< 10 s` trigger the red error band (`band err`) and preserve the failure counter.

### 1.3 Prophet-6 Analog Filter (`RED-01` & `ERR-11` on Linux `6.12 LTS`)

1. **`GPIO5_IO05` (Pin `133`, `SEL_xDSF_THRU`) Strictly Held `0` via `gpiochip` (`GPIO_V2`):**
   - `6.12` exposes named lines: `SEL_xDSF_THRU` (`GPIO5_IO05`), `LMT_xOFF_ON` (`GPIO5_IO06`), `MIDI_PASS` (`GPIO1_IO05`), each booting at `0` with pad pull-down so released lines idle at `0`.
   - Open via Linux **GPIO v2 character device ABI** (`GPIO_V2_GET_LINE_IOCTL` on `/dev/gpiochip*`, resolved strictly by line name `"SEL_xDSF_THRU"` — never hardcoded bank/chip index or legacy sysfs GPIO or `/dev/gpiodrv`!).
   - Request with `GPIO_V2_LINE_FLAG_OUTPUT`, `config.attrs` initial value = **`0`**, consumer tag `"sp16live-dsf"`. Expose **zero** public setter method for `SEL_xDSF_THRU` in safe Rust; the handle stays owned and held `0` for the entire process lifetime (`ERR-11`).
   - **Documented Field-Note Caveat:** Static analysis of stock `EP085_Main_R` shows stock driving pin `133 = 1` when analog filter is `MASTER` + `ACTIVE`, whereas `ERR-11` classified `1` as Factory Audio Test Mode. Because `133 = 1` audio routing remains **unverified on `6.12` hardware**, `SP16:LIVE v3` holds `SEL_xDSF_THRU = 0` unconditionally until dedicated hardware characterization proves otherwise. Bypass/active toggles **digitally** inside `AnalogFilterSlot`.
   - `LMT_xOFF_ON` (`GPIO5_IO06`, pin `134`): requested via `GPIO_V2` as output, initial `0` (input limiter OFF, matching stock boot default), toggleable via typed `InputLimiter(bool)`.
   - `MIDI_PASS` (`GPIO1_IO05`, pin `5`): requested via `GPIO_V2` as output, initial `0`, automatically reset to `0` on release/exit. **Note `6.12` caveat:** userspace cannot re-mux `GPIO_7` (UART2 TX) low as stock's `midi_thru.ko` does, so `MIDI_PASS = 1` requires explicit hardware verification before enabling in release.
2. **`DAC7811` (`IC6400`, HPF Cutoff CV) on `6.12` `spidev` (Core 2 `SCHED_FIFO 50`):**
   - **Bus / Node:** **ECSPI5 CS0** (`/dev/spidev4.0`, `SPI_MODE_1`, **`1.5 MHz`**, `16`-bit words).
   - **Wire Framing (NO kernel shim on `6.12`!):** Unlike `3.0.101` `/dev/dac_spi4.0` (which took LE bytes and injected `0x1000`), `6.12` raw `spidev` requires **MSB-first (big-endian) 2 bytes** with explicit control nibble `0001` ("Load and update"):
     ```rust
     /// Strictly clamped to calibrated [4, 3276] (DAC7811-CLAMP).
     #[repr(transparent)]
     #[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
     pub struct Dac7811Code(u16);

     impl Dac7811Code {
         pub const MIN: u16 = 4;
         pub const MAX: u16 = 3276;
         pub const CMD_WRITE_LOAD: u16 = 0x1000;
         #[inline]
         pub const fn new_clamped(raw: u16) -> Self {
             Self(if raw < Self::MIN { Self::MIN } else if raw > Self::MAX { Self::MAX } else { raw })
         }
         #[inline]
         pub const fn to_be_wire(self) -> [u8; 2] {
             let word = Self::CMD_WRITE_LOAD | self.0;
             word.to_be_bytes()
         }
     }
     ```
   - **LUT & Slew Law:** Apply the calibrated stock exponential LUT (`0x0085d450`, flat `4` for index `<= 56`), pass through a **`50 ms` IIR slew filter** (`alpha = dt_ms / 50.0`, reject `slew_ms < 50`), and write SPI only when the clamped integer code changes.
3. **Unity Gain, Polarity & Latency Calibration (`RED-01`):**
   - `SEND_GAIN: f32 = 0.5` (`-6.02 dB`, reserves `6 dB` headroom before `S24_LE` for `DRIVE > 0`)
   - `RETURN_GAIN: f32 = 2.1672` (`+6.72 dB` observed net round-trip compensation)
   - **Phase Inversion:** Mandatory **`180°` negate** (`-ret_l`, `-ret_r`) on FilterReturn ADC (`IC6001 AK5386VT`), matching measured `-0.978413` signed click correlation (`-0.969293` chirp correlation).
   - **Ping Auto-Calibration Rule:** Ping cross-correlation **MUST be strictly signed** (use raw `corr`, **NEVER** `corr.abs()` / `fabs()`!) so phase polarity inversion is detected rather than masked.
   - **Latency Metadata:** Measured `804`-sample total round-trip at `256×3` (`512` TX ring + `292` HW), **`36` samples (`0.816 ms`) net codec+filter lag** exposed as metadata (minimal-delay design without forced global PDC ring allocation).

### 1.4 Audio Triple-SSI, RT Determinism & `6.12 LTS` Platform Invariants

1. **ONE Mandatory `spawn_rt_thread()` Trampoline (Closing P0-3 Forever):**
   - Every RT/DSP/audio thread (`AudioRt`, `ForkJoinWorker`, `DiskStreamer`, `UsbAudio`, `OfflineRender`) **MUST** be created solely via `sp16_audio::rt::spawn_rt_thread(spec, f)`. Direct calls to `std::thread::spawn`, `std::thread::Builder::spawn`, or `libc::pthread_create` inside `sp16-audio` and `sp16-dsp` are **hard-banned** via `clippy.toml` `disallowed-methods` (`#![deny(clippy::disallowed_methods)]`).
   - Exact entry sequence inside `spawn_rt_thread()` **before invoking `f()`**:
     1. Set thread stack `>= 1 MiB` (`1,048,576 B`) and pre-fault stack pages (`4 KiB` stride touch on non-RT init).
     2. Pin CPU affinity per canonical 4-core matrix:
        - **Core 0:** UI / GLES2 `etnaviv` / Store / Pro DJ Link Net (`SCHED_OTHER`)
        - **Core 1:** Audio & SDMA IRQs (`sp16-audio-irqs`) + lazy `ForkJoin` (`SCHED_FIFO 80`) + `DiskStreamer` (`SCHED_FIFO 45`) + CLAP non-RT worker (`SCHED_OTHER`)
        - **Core 2:** Panel SPI (`SCHED_FIFO 90` w/ bounded `3 ms` sleep) + Touch Strip (`SCHED_FIFO 70`) + MIDI I/O (`SCHED_FIFO 75`) + `DAC7811` (`SCHED_FIFO 50`)
        - **Core 3 (`nohz_full=3 rcu_nocbs=3`):** `audio-rt` (`SCHED_FIFO 95`, `<= 7` syscalls/block, `0` IRQs)
     3. Set `SCHED_FIFO` priority (`95` on Core 3 `audio-rt`, `80` `ForkJoin` on Core 1, `45` `DiskStreamer` on Core 1, `90/75/70/50` on Core 2).
     4. Install per-thread **`sigaltstack` (`64 KiB`)** so `SIGSEGV` stack-overflow still runs `CrashGuard`.
     5. **Enable ARMv7 VFPv3 `FPSCR.FZ | FPSCR.DN` (`0x0300_0000`):**
        - `FZ = 1 << 24` (`0x0100_0000`, Flush-to-Zero) and `DN = 1 << 25` (`0x0200_0000`, Default NaN). Combined architectural control mask = **`0x0300_0000`** RMW (note: full runtime `FPSCR` snapshot reads `0x6300_0010` when NZCV + sticky IXC flags are set).
        - Assert read-back `(vmrs_fpscr() & 0x0300_0000) == 0x0300_0000`; abort thread startup if unset.
     6. Install `KeepDenormalMode` RAII guard around every foreign call (`clap_plugin::process()`), saving/restoring `0x0300_0000` only if cleared (zero-write fast path).
2. **Memory Locking (`ERR-12` Hard Belt):**
   - Call **`mlockall(MCL_CURRENT)` ONLY** — **NEVER** `MCL_FUTURE` (blocks `galcore` on `3.0.101`, and risks pinning unexpected `etnaviv`/Mesa BOs, dynamic mmap scratch, or plugin allocations past the `832 MiB` ceiling on `6.12` with `0` swap).
   - Call `mlockall(MCL_CURRENT)` once after core runtime init & before spawning plugins; pre-touch `SamplePool` & `StreamRing` pages on worker threads at `4 KiB` stride (never inside RT thread).
3. **Triple-SSI ALSA Contract (`RED-09` & `6.12` Card Naming):**
   - **Never hardcode card indices** (`card 0`/`card 1` differ from `card 1`/`card 2` on `6.12`!). Open strictly by ALSA card name:
     - `SSI1`: **`hw:ak4458audio,0`** — `16ch S16_LE TDM256` (even slot pairs `12/14` MAIN, `8/10` OUT 3-4, `4/6` OUT 5-6, `0/2` OUT 7-8; 32-bit wire sample packed hi/lo across `(2k, 2k+1)`).
     - `SSI2`: **`hw:ak4452audio,0`** — clock master, `2ch S24_LE` (never `S32_LE`), `PHONES` playback + `LINE IN` (`IC5203 AK5386VT`) capture.
     - `SSI3`: **`hw:ak4452audio,1`** — slave of `SSI2` via AUDMUX (`PTCR 0x8C400800`, `AUD6` clock pads remain inputs), `2ch S24_LE`, `FilterSend` playback (always zero-fed when idle so clock never stalls) + `FilterReturn` capture.
   - **Clock Ground Truth:** PLL4 stays bypassed to external `CY2302` **`45.1584 MHz` (`1024 fs`)** (`44,099.86–44,099.87 Hz` measured on `6.12`, patch `0006` clears stale dual-FIFO `TFEN1`/`RFEN1`/`TCH_EN` bits after `kexec`). **Never** re-rate PLL4 or run `alsactl restore` (overwrites AK4458 short-delay-sharp filter!).
   - **Single Process, Zero `snd_pcm_link()`:** Open all 5 streams unlinked inside `sp16live` (`SSI2` master opened before `SSI3` slave). Period range clamped `[32..2048]` (`64×2` / `64×4` RT baseline, `48×2` validated `0` XRUNs/300 s on `6.12`; `128×3` / `256×3` selectable in Utility).
   - **Strict Slave-First Teardown (`RED-09`):** Join Core 3 RT audio thread, then drop & close strictly in order:
     `ak4452audio,1 capture -> ak4452audio,1 playback -> ak4452audio,0 capture -> ak4452audio,0 playback -> ak4458audio,0 playback`
     (enforced by `Drop` order in a single `CodecGroup` owner struct — impossible to reverse!).
   - **DAC Sign & Soft-Clip:** Negated `-mainGain` (`-0.5f`) and `-phonesGain` (`-0.5f`) on AK4458/AK4452 packing (DAC phase inversion); positive `sendGain = 0.5f`; C1-transparent `softClipDacUnit` (`0.95f` knee, `0.999f` asymptote, non-finite -> `0.0f`).
4. **ARMv7 NEON NaN-Safe Sanitization & Clamp (`native/sp16-neon`):**
   - **Silicon Trap:** ARMv7 NEON has **no** `vmaxnm.f32`/`vminnm.f32` (ARMv8 only!). ARMv7 `vmax.f32`/`vmin.f32` propagate `NaN` regardless of operand order.
   - **Mandatory Boundary Sanitizer (`sp16_neon_scrub_nonfinite_f32`):** Applied at every **CLAP output**, **FX slot output**, **DSF return**, **sample decoder output**, and **master/phones/send bus boundary** before DAC packing:
     - Reinterpret lane bits as `uint32x4_t` (`vreinterpretq_u32_f32`).
     - Compute finite mask: `exp_mask = vdupq_n_u32(0x7F80_0000); finite = vmvnq_u32(vceqq_u32(vandq_u32(bits, exp_mask), exp_mask));` (catches `qNaN`, `sNaN`, `-qNaN`, `+Inf`, and `-Inf` in 2 branchless cycles!).
     - Also flush subnormals (`(bits & 0x7F80_0000) == 0` -> `0.0f` preserving clean `+0.0f`) as software belt alongside `FPSCR.FZ`.
     - Replace non-finite lanes with `0.0f` via `vbslq_f32(finite, x, vdupq_n_f32(0.0))`, **then** apply `vmaxq_f32(vminq_f32(clean, vdupq_n_f32(max)), vdupq_n_f32(min))`.
   - **Mandatory Test Vectors (`qemu-arm` + host):** `0.0`, `-0.0`, `qNaN (0x7FC0_0000)`, `sNaN (0x7F80_0001)`, `-qNaN (0xFFC0_0000)`, `+Inf`, `-Inf`, subnormal `1e-40`, `-1e-40`, `+1e38`, `-1e38`, and `±1.0` — scalar and NEON outputs MUST be **bit-exact** (`to_bits()`).
5. **Additional `6.12 LTS` Display, GPU, Thermal & Kernel Guardrails:**
   - **Display / GPU (`imx-drm` + `etnaviv`):** Bind DRM `card0` (`GC2000 rev 5108`, `GC320`, `GC355`) via Mesa `kmsro`. Never leave `ETNA_MESA_DEBUG=perf` set in release. Never reuse an in-flight VBO (3-slot ring, `<= 1` upload/frame). On exit/crash, release DRM master (`DRM_IOCTL_DROP_MASTER`) so `fb0` resets cleanly without hanging `imx-drm`.
   - **Backlight:** Legacy `3.0.101` `/sys/class/backlight/backlight` path remains permanently banned in `path_guard`. On `6.12`, write only the DT-matched `pwm-backlight.1` brightness node verified via `of_compatible` (`max_brightness = 248`, calibrated steps `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`).
   - **Thermal Scale Awareness:** `6.12` `imx_thermal` reads `~4.0–4.6 °C` **higher** than stock two-point fuse calibration for identical silicon temperature. Poll `/sys/class/thermal/thermal_zone0/temp` on Core 0 at `0.5 Hz` (non-RT); emit UI warning at `>= 65 °C` mainline (`~60.5 °C` stock) and force non-essential CLAP/UI frame-rate throttling at `>= 75 °C` mainline.
   - **Disable USB Auto-Exec & `STAGE_LOCK`:** `STAGE_LOCK = ON` by default (`0` TCP listening ports in live mode; SSH/HTTP permitted only via `sp16_dev=ssh,http` boot cmdline flag in lab). Secondary USB-A drives mount `nodev,nosuid,noexec`.

### 1.5 Async-Signal-Safe Emergency Crash Guard (`SIGSEGV`/`SIGABRT`/`SIGFPE`/`SIGBUS`/`SIGTERM` + `panic = "abort"`)

- Cargo workspace `[profile.release]` sets **`panic = "abort"`** (zero unwinding across `extern "C"` CLAP FFI boundaries, smaller binary, deterministic exit).
- At startup (before opening audio or spawning workers), `sp16_app::hw::crash_guard::install()` initializes:
  1. Static `.rodata` **128-byte pre-swab32'd, CRC-16/X-25-sealed `TX_HARD_MUTE_FRAME`**: `TX[0]=0x02`, `TX[1..=96]=0`, **`TX[102]=1`** (`HardMute`), **`TX[103]=0`** (never power-cut on recoverable crash), `TX[110]=1`, `TX[119]=0xAA`, valid CRC at `[124..125]`.
  2. Static `.rodata` C path `b"/run/sp16-crash.log\0"` (tmpfs `/run`, **never** FAT32 inside signal handler!).
  3. Lock-free `static AtomicI32` descriptors populated on open and cleared to `-1` on normal close: `PANEL_SPI_FD`, `DRM_CARD_FD`.
  4. `sigaltstack()` (`64 KiB`) on **every** thread (main + RT + workers), and `sigaction()` with **`SA_ONSTACK | SA_SIGINFO | SA_RESETHAND`** for `SIGSEGV`, `SIGABRT`, `SIGFPE`, `SIGBUS`, `SIGTERM` (and `SIGILL`).
  5. Re-entrancy guard `static AtomicBool CRASH_ENTERED = AtomicBool::new(false)` — second fault immediately calls `libc::_exit(128 + sig)`.
- **Exact Async-Signal-Safe Execution Sequence (`< 50 ms` total, ZERO heap alloc, ZERO `Mutex`, ZERO `std::fmt`, ZERO `println!`):**
  1. `if CRASH_ENTERED.swap(true, Ordering::SeqCst) { _exit(128 + sig); }`
  2. **Speaker-Pop Protection FIRST:** Load `PANEL_SPI_FD`. If `>= 0`, issue raw `syscall(SYS_ioctl, fd, SPI_IOC_MESSAGE(1), &xfer)` pointing at `.rodata` `TX_HARD_MUTE_FRAME` (`len = 128`, `speed_hz = 1_500_000`, `bits_per_word = 32`, `cs_change = 0`; bounded `2` retries on `EINTR`/`EAGAIN` — zero unbounded loop!).
  3. **Release DRM Master:** Load `DRM_CARD_FD`. If `>= 0`, issue raw `syscall(SYS_ioctl, fd, DRM_IOCTL_DROP_MASTER, 0)` so `imx-drm` releases `card0` immediately and `sp16-app-init.sh:reap_app()` does not hang waiting on GPU teardown.
  4. **Bounded Crash Metadata Flush (`/run/sp16-crash.log`, hard cap `< 65,536 B`):**
     - `open("/run/sp16-crash.log", O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0o600)`.
     - Format using fixed `2,048 B` stack buffer + pure `no_std` integer-to-hex encoder (zero `format!`): `version`, `signal` (or `PANIC`), `si_code`, `si_addr`, `pid`, `tid`, `uptime_s` (read from `CLOCK_MONOTONIC` raw syscall), ARMv7 `ucontext_t` (`pc`, `lr`, `sp`, `fp`, `cpsr`, `r0..r12`, `fault_address`), atomic `LAST_PHASE` enum ID, atomic `ACTIVE_CLAP_ID_HASH` (`u64`), atomic `BUDGET_USED_BYTES` (`u64`), and up to `16` frame PCs if FP chain valid and page-aligned (skipping unaligned pointers).
     - Single bounded `write()` loop capped strictly at **`65,536 B`**, `fsync(fd)`, `close(fd)`.
  5. **Reboot-Surviving Diagnostic Line (`ramoops` Caveat):** Because `ramoops` does **not** survive `6.12 -> stock -> 6.12`, write one compact `<= 512 B` ASCII summary line (`SP16_CRASH sig=<N> pc=0x<hex> lr=0x<hex> phase=<P> clap=0x<h>\n`) to `STDERR_FILENO` (`fd 2`), which `sp16-app-init.sh` appends from `$APP_LOG` to `<session>/k612-init.log` before `make_readonly()`.
  6. **Clean Exit:** Call `libc::_exit(exit_code)` (`128 + sig`, or `101` for Rust `panic = "abort"`). PID 1 (`sp16-app-init.sh`) reads `/run/sp16-next` (defaults to `menu`), flushes storage, calls `sp16-wdog --flush`, and triggers `1 s` WDOG1 timeout reset back to `sp16boot` cleanly without speaker pop or hung GPU.
- **Rust Panic Hook (`std::panic::set_hook`):** Atomically records panic location line/col + truncated message bytes (`<= 256 B`, fixed buffer, no alloc if `panic_in_progress`), executes `emergency_quiesce()`, and terminates via `_exit(101)`.

### 1.6 Legacy `3.0.101` Hazards Eliminated vs `6.12 LTS` Controls Retained

| Hazard / Trap | Stock `3.0.101` Status | Status on Mainline `6.12 LTS` | SP16:LIVE v3 Control |
| :--- | :--- | :--- | :--- |
| `H-05` `/dev/gpiodrv` `read(93)` cuts power | Lethal | Eliminated (no `/dev/gpiodrv`) | Never touch `GPIO3_IO29` (`93`) anywhere; `GPIO_V2` named lines only |
| `ERR-12` `mlockall(MCL_FUTURE)` + `galcore` `BUG_ON` | Deadlock | `galcore` absent (`etnaviv` used) | Retained belt: `MCL_CURRENT` only (0 swap, protects `832 MiB` budget) |
| `INV-MS-BL` `/sys/class/backlight/backlight` Oops | Kernel Oops | Driver replaced by `pwm-backlight` | Legacy path banned in `path_guard`; DT-verified `pwm-backlight` only |
| `0x40047000` `/dev/backlight` vs `/dev/din_midi` collision | Ioctl collision | Eliminated (`pwm-backlight` + RawMIDI) | Separate typed devices; `fstat()` `(major, minor)` check retained |
| `ERR-09` / `imx-ssi.c:384` multi-process SSI freeze | Deadlock | Replaced by `fsl_ssi` + patch `0006` | Single-process unlinked 5-stream + strict `RED-09` slave-first `Drop` |
| `codec_reg` NULL-pointer Oops / `PGC 0x020DC260` abort | Oops / Bus error | `6.12` debugfs safe; `PGC` still forbidden | Zero `/dev/mem` access anywhere in `labestiaroot/sp16live` |
| `CDC-SPI-32` `0x40017006UL` `2 s` stall | `2,000 ms` stall | Replaced by `spidev` | Raw `spidev` mode 3 single-reg framing; ioctl `0x40017006UL` banned |
| `subucom` `1.01 s` all-`0x00` blocks & SDMA XRUNs | Driver handled | Userspace `spidev` responsibility | `XREADY2` gate + `SPI_CS_WORD` + PIO-only `ecspi1` + Core 2 `FIFO 90` w/ bounded sleep |
| `kexec` stale dual-FIFO half-rate (`22.05 kHz`) | N/A | `6.12` hazard (fixed by patch `0006`) | Startup `hw_params` / `44,100 Hz` rate sanity probe + alert |
| `sp16-wdog` starvation by RT test loop | N/A | New `6.12` WDOG1 reset hazard | Core 2/0 RT threads bounded sleep; `sp16-wdog` at `FIFO 99`; app never opens `/dev/watchdog` |
| `ramoops` cleared across `6.12 -> stock -> 6.12` | N/A | Observed on HW | `/run/sp16-crash.log` + `STDERR` compact summary captured into `k612-init.log` |

---

## 2. FAT32 Power-Cut Crash Safety (`sp16-model::store::AtomicFs`) — Closing P0 #2 Forever

### 2.1 Why POSIX Atomic Rename Fails on FAT32 (Hardware-Observed Reality)

On real SP-16 hardware, unclean resets leave FAT32 mounting read-only with `"clusters badly computed"`. Two root causes make naive POSIX save code fatally unsafe on `vfat`:
1. **Non-atomic directory rename:** FAT32 writes the new directory entry before clearing the old one. A power cut mid-rename leaves **two directory names pointing to the same starting cluster chain** — calling `unlink()`/`remove_all()` on either frees live clusters still referenced by the other!
2. **No hard links + buffered metadata:** `link()` returns `-EPERM` on `vfat`, and `fsync(file)` alone does **not** guarantee the directory entry or FAT chain hit media without `fsync(dir_fd)` (plus `sp16-wdog --flush` on block cache at shutdown).

### 2.2 Single Canonical `.sixteen` CBOR v2 Bundle Layout (Zero Shadow / Legacy Files)

Every project bundle directory is strictly `<name>.sixteen/` located as a sibling inside `<projects_root>/`. **One canonical schema, zero aliases:**
- `manifest.cbor` — schema version `2`, bundle UUID, chunk table listing exact byte length and **CRC-32C (Castagnoli)** for every chunk.
- `project.cbor` — global project metadata, settings, master/send FX, AFS routing, Arrangement, active focus.
- **`scene-01.cbor .. scene-16.cbor`** — **SOLE** canonical per-rack/scene chunk filename.
  - **BANNED:** `rack-01.cbor .. rack-16.cbor` (or any duplicate/shadow alias). `AtomicFs::open()` **rejects with `SchemaConflict`** if both `rack-XX.cbor` and `scene-XX.cbor` exist inside a bundle — never silently picks one or merges them!
- `samples/`, `plugins/`, `source/` — carried over via verified copy (never symlinks).
- **No staging inside `B/`:** All staging folders `B.tmp-<pid>-<8hex>/`, sealed folder `B.new`, backup `B.bak`, journal `B.commit`, and orphan backups `B.orphan-<seq>` live as **siblings in `<parent>/`**, never inside `B/`.

### 2.3 Canonical 6-Phase `B.commit` WAL Protocol

Before any write, `AtomicFs` acquires an exclusive per-bundle in-process lock + POSIX `flock(LOCK_EX | LOCK_NB)` lockfile (in `/run/sp16-locks/`, **never** on FAT32!) and runs **Step 0 (Pre-Read Recovery)** and **Free-Space / Mount Preflight**:

- **Mount Health Check:** Parse `/proc/self/mountinfo` for the volume backing `<parent>`; if mounted `ro` (`,ro,`), immediately refuse writes and transition store to `ReadOnlyEmergency` (operator banner + zero silent data loss).
- **Free-Space Floor (`H-9`):** Query `statvfs()`. On internal eMMC (`/dev/mmcblk0p1`), require **`>= 256 MiB` (`268,435,456 B`) free** *after* accounting for `staged_bytes` (`>= 2× staged_bytes + 16 MiB` headroom on USB sticks). Fail cleanly with `InsufficientSpace` before touching any file.
- **Symlink & Traversal Jail:** Every `relativePath` is validated against `is_plain_relpath()` (no leading `/`, no `\`, no `..`, no empty segments, no `.`-prefixed control names, no NUL bytes, FAT32-safe ASCII/LFN sanitized). All opens use `O_NOFOLLOW | O_CLOEXEC`.

| Phase | Journal `B.commit` Content (Synced BEFORE Operation) | Mutating Filesystem Operation | Durability Barrier |
| :--- | :--- | :--- | :--- |
| **0. `PRE_RECOVER`** | Read existing `B.commit` / scan siblings `B.tmp-*`, `B.new`, `B.bak` | Resolve torn/interrupted prior commit **BEFORE** creating `B.tmp-*` or calling `carry_over()` | `fsync(parent)` after any rename/clean |
| **1. `STAGING`** | *(none yet; `B.tmp-<pid>-<8hex>/` is strictly disposable)* | Write dirty files (`O_WRONLY \| O_CREAT \| O_EXCL \| O_NOFOLLOW`); run verified `carry_over()` for unchanged chunks + `samples/` + `plugins/` + `source/` (skip symlinks, verify exact byte count + CRC-32C) | `fsync(file_fd)` per file + `fsync(subdir_fd)` per subdir |
| **2. `SEAL`** | `v1\nstep=seal\ntmp=<name>\nsha=<manifest_crc32c>\n` → `fsync` → `fsync(parent)` | `rename(B.tmp-<pid>-<8hex>, B.new)` | `fsync(parent)` |
| **3. `MOVE_OLD`** | `v1\nstep=move-old\n` → `fsync` → `fsync(parent)` | If `B` exists: `rename(B, B.bak)` | `fsync(parent)` |
| **4. `INSTALL`** | `v1\nstep=install\n` → `fsync` → `fsync(parent)` | `rename(B.new, B)` | `fsync(parent)` |
| **5. `CLEAN`** | `v1\nstep=clean\n` → `fsync` → `fsync(parent)` | Verify `B/manifest.cbor` CRC-32C; `remove_all(B.bak)` | `fsync(parent)` |
| **6. `COMMITTED`** | Delete `B.commit` | *(complete)* | `fsync(parent)` |

- **Single-File Atomic Commit (`config/sp16live.cbor`, Presets, Sidecars, `/run/sp16-next`):**
  `<target>.tmp-<pid>-<8hex>` (`O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC`) → write all bytes → `fsync(file_fd)` → `close(file_fd)` → `rename(tmp, target)` → `fsync(parent_fd)`.
- **Pre-Install vs Post-Install Failure Semantics:**
  - `EIO` / `EROFS` / `ENOSPC` during Phases 1–2: abort, delete `B.tmp-*` (never shared clusters), leave `B` untouched, surface error to UI.
  - Failure during `fsync(parent)` **after** Phase 4 (`INSTALL`): **do NOT delete `B.bak`**, return `CommitUncertain` to UI so `B.bak` survives for next `recover()`.

### 2.4 Mandatory Pre-Read Recovery Rules (BEFORE Any `carry_over()`)

`AtomicFs::recover_leftovers(projects_root)` runs once at startup **and** `AtomicFs::recover(bundle)` runs at the entry of **every** `open()` and `save()` **before** any `carry_over()`:
1. Parse `B.commit` strictly (`<= 4 KiB`, reject `..`, `/`, NUL, unknown step).
2. **Torn-Rename Detection (Shared Cluster Safety):** If `B.commit` names a rename `(src -> dst)` and **both** `src` and `dst` exist simultaneously (e.g., `B.new` AND `B` on `step=install`, or `B` AND `B.bak` on `step=move-old`):
   - **NEVER call `unlink()` or `remove_all()` on either entry** (renaming moves only the directory slot and frees zero clusters!).
   - Rename the stale entry aside to `B.orphan-<next_seq>` (`fsync(parent)`).
   - Validate `manifest.cbor` CRC-32C of the surviving candidate; promote the newest complete verified bundle to `B` (`fsync(parent)`).
   - Set `needs_disk_check = true` (persist notice prompting offline `fsck.fat` on host; never run `fsck.fat` on a mounted volume). Emit warning if `orphan_count >= 8`.
3. **Clean Interrupted Recovery (no torn rename):**
   - `B.tmp-*` present without `B.new` → safe to delete (`remove_all`, `fsync(parent)`).
   - `B.new` present & CRC-32C valid & `B` absent → roll forward (`MOVE_OLD` if `B` exists, `INSTALL`, `CLEAN`).
   - `B.new` absent & `B` absent & `B.bak` present → roll back (`rename(B.bak, B)`, `fsync(parent)`).
   - `B` valid & `B.bak` present (no torn flag) → finish `CLEAN` (`remove_all(B.bak)`, `fsync(parent)`).

### 2.5 USB-B Mass Storage (`S1R72V27`) & USB-A `USB STOP` Coordination

- **Hardware Truth:** USB-B uses an external Epson `S1R72V27` (`2b73:0015`). Stock's USB Mass Storage script exported the **whole `/dev/mmcblk0`** (allowing a host PC to corrupt LBA `0..15`!).
- **Strict `StorageLease` Mutual Exclusion State Machine:**
  - `Active` → `Draining` → `Unmounted` → `MassStorage` → `Remounting` → `Active` (single atomic owner in `sp16-app` / `sp16-model`).
  - **Refusal Conditions (Fail-Closed):**
    1. Refuse entering `MassStorage` while transport is playing/recording, while any `AtomicFs` commit is in flight, while `S1R72V27` gadget capability is unverified, OR while `$BOOTMENU_STICK` resides on the target volume (`sp16_source=emmc` cannot unmount its own session volume!).
    2. **NEVER export raw `/dev/mmcblk0`** — only a partition-scoped LUN (`/dev/mmcblk0p1` when enabled by gadget config) with `ro=0` strictly after clean unmount.
    3. Before `umount`: close all `AtomicFs` handles, log sinks, sample-stream readers, recorder writers, and CLAP state FDs on that mount → `sync()` → `umount2(mount, 0)` (**NEVER `MNT_DETACH` / lazy unmount** while writes remain!). If `EBUSY`, abort cleanly and remain `Active`.
    4. Refuse switching out of `MassStorage` while `/sys/class/udc/*/state` starts with `"configured"`.
  - **USB-A `USB STOP` (`RX[5]` bit `6`):** Runs the same `Draining -> Unmounted` path on non-session USB-A sticks (refuses unmounting `$BOOTMENU_STICK`), displaying `SAFE TO REMOVE` only after `umount2()` returns `0`.

---

## 3. Central `1 GiB` (0-Swap) `MemoryBudget` Controller — Closing Systemic Flaw #8 Forever

Physical DDR3 on TORAIZ SP-16 is **`1,024 MiB` (`1,073,741,824 B`) with `0` swap**. Uncoordinated per-subsystem allocation causes the Linux OOM-killer to kill the groovebox mid-performance. Every dynamic heap reservation exceeding `64 KiB` (or any pool/cache growth) in `SP16:LIVE v3` **MUST** hold a RAII `BudgetGuard<'_>` obtained from `sp16_core::memory::MemoryBudget` via lock-free atomic compare-exchange (`compare_exchange_weak`).

### 3.1 Exact Hard Byte Ceilings (Sum = `1,024 MiB` / `1,073,741,824 B`)

| Pool / Partition | Hard Ceiling (MiB) | Hard Ceiling (Exact Bytes) | Ownership & Exact Enforcement Rule |
| :--- | :---: | :---: | :--- |
| **OS / Kernel / Initramfs / DRM / Mesa / OOM Reserve** | **`192 MiB`** | `201,326,592` | **Non-app reserve:** Kernel text/slabs/DMA/ramoops (`64 MiB`) + initramfs/`/run` tmpfs (`32 MiB`, `APP_LOG <= 1 MiB`, `INIT_LOG <= 256 KiB`, `sp16-crash.log <= 64 KiB`) + `etnaviv`/`imx-drm`/CMA/Mesa `kmsro` (`48 MiB`) + OOM emergency cushion (`48 MiB`, `min_free_kbytes >= 16384`). |
| **`SamplePool`** | **`448 MiB`** | `469,762,048` | Atomic CAS reservation **before** allocation (eliminates concurrent load race oversubscription!). Pages pre-touched (`4 KiB` stride) on Core 1 worker thread, never RT thread. |
| **`CLAP` Plugin Budget** | **`128 MiB`** | `134,217,728` | Tracks DSO `MAP_PRIVATE` text/data/bss (from `/proc/self/smaps_rollup` delta across `dlopen()`), per-instance buffers, `.clapstate` cache (`<= 64 MiB` total, `<= 16 MiB` single blob), **and permanently charged `ManuallyDrop` quarantined DSOs**. |
| **`UndoLog`** | **`64 MiB`** | `67,108,864` | Structural delta commands only (never full-project clones; `max_groups = 256`). Oldest entries evicted FIFO when `>= 90%` (`57.6 MiB`). |
| **`DevicePool` / Built-in FX / DSP** | **`64 MiB`** | `67,108,864` | `16×16` sparse chains (`<= 64` active track chains), `64` voices, `32` stretch lanes, `StreamRing` (`512 KiB`), `RetireQueue` (`1024`), `DspBudgetGovernor`. |
| **`Import` / Parser Scratch** | **`64 MiB`** | `67,108,864` | Bounded arena for `.prj` / `vltrgzip` / `StockZip` / `.flac` / `.wav` / `.cbor` / `.midnam` / `.zss`. Released immediately on parse return or error. |
| **`UI` / Textures / Fonts / Atlases** | **`32 MiB`** | `33,554,432` | Glyph atlases, waveform thumbnails, client-side DRM/Mesa staging, 3-slot VBO ring (`3 × 128 KiB`). |
| **`Core` Runtime / Stacks / IPC / Net / Panel** | **`32 MiB`** | `33,554,432` | Binary text/rodata, `<= 16` thread stacks (`1 MiB` virtual / `<= 8 MiB` locked resident), lock-free SPSC/MPSC queues, `ProDjLink` (`SO_RCVBUF = 64 KiB`), `AtomicFs` I/O buffers. |
| **App Hard Total (`RSS_MAX`)** | **`832 MiB`** | **`872,415,232`** | Enforced by global `total_used: AtomicUsize` CAS ceiling alongside per-pool ceilings. |
| **Physical DDR3 Total (0 swap)** | **`1,024 MiB`** | **`1,073,741,824`** | `192 + 832 = 1,024 MiB` exact. Zero Linux OOM-killer risk. |

### 3.2 Atomic CAS Reservation Contract & Pressure Degradation Policy

- **Zero Race Oversubscription:**
  ```rust
  pub fn try_reserve(&self, pool: BudgetPool, bytes: usize) -> Result<BudgetGuard<'_>, BudgetError> {
      // 1. Checked arithmetic (zero integer overflow on untrusted lengths)
      // 2. CAS loop on per-pool AtomicUsize ensuring (cur.checked_add(bytes) <= pool.limit())
      // 3. CAS loop on global AtomicUsize ensuring (gcur.checked_add(bytes) <= GLOBAL_APP_LIMIT)
      //    On global failure, roll back per-pool counter before returning Err(BudgetError::GlobalExceeded)
      // 4. Return RAII BudgetGuard whose Drop subtracts `bytes` with Release ordering.
  }
  ```
- **Reconciliation Drift Check (`0.5–1 Hz` Core 0 `SystemMonitor`):** Sample `/proc/self/statm` RSS; compare against `MemoryBudget::global_used()` + untracked glibc/plugin heap overhead. If `actual_rss > 784 MiB` (`94%` of `832 MiB`, catching rogue `malloc()` inside closed-source `.clap` DSOs that bypass `MemoryBudget`!), immediately lock down new CLAP loads, block new non-streaming sample loads, evict LRU caches, and emit high-priority UI warning (`MEMORY CRITICAL`).
- **Thresholds:**
  - **`75%`** of any pool: telemetry warning + background LRU trim.
  - **`90%`** of `SamplePool` (`403.2 MiB`): evict unpinned LRU samples; auto-route samples `> 60 s` to `DiskStreamer`.
  - **`100%`** of any pool or `832 MiB` global: deterministic `BudgetError` refusal — **playback keeps running uninterrupted**.
- **Process `oom_score_adj` Policy:** `/bin/sp16-wdog` = `-1000` (never OOM-killed); `sp16-app-init.sh` PID 1 = protected by kernel; `sp16live` relies on `MemoryBudget` hard refusal so OOM-killer is never triggered.

### 3.3 Strict Import & Parser Hard Caps (`<= 64 MiB` `Import` Pool)

| Format | Max Input File | Max Decompressed / Decoded Bytes | Structural / Object Caps | Numeric / Content Guards |
| :--- | :---: | :---: | :--- | :--- |
| **`.sixteen` CBOR (`manifest` / chunks)** | `manifest <= 1 MiB`, chunk `<= 64 MiB` | `64 MiB` | `depth <= 64`, `max_map_entries <= 4,096` (`O(n log n)` / hash dup check, never `O(n²)`), `max_array_entries <= 16,384`, `max_total_values <= 131,072`, `unknown_fields <= 64/obj` | Reject indefinite lengths (`info==31`), CBOR tag 6, trailing bytes, Type Juggling (`rack/track/pattern` validated in `i64` before cast: `0..15`, `0..15`, `0..63`), ban `rack-XX.cbor` shadows |
| **`.prj` / `vltrgzip` `ValueTree` & `StockZip`** | `64 MiB` | **`64 MiB`** (abort inside `inflate` loop!) | `depth <= 64`, `max_children <= 4,096`, `max_zip_entries <= 4,096`, `max_nodes <= 131,072`, `max_string <= 1 MiB`, `wav_dat <= 64 KiB` | Adler-32 verified, reject Zip64/encrypted/symlink entries, `is_plain_entry_name()`, **`finite_clamp()`** (never `f32::clamp(NaN, ...)`!) |
| **`.flac` / `.wav` / `.aiff` / `.aifc`** | `256 MiB` (streamed) | `64 MiB` scratch (or `SamplePool` reservation) | `max_chunks <= 1,024`, `channels in 1..=8` (`1..=2` live codec), `sample_rate in 8_000..=192_000`, `checked_mul` for `frames * ch * sizeof(f32)` | Bounded non-stdio reader; warn `> 600 s` (stream from disk); sanitize non-finite floats; never emit `S32_LE` to `AK4452` |
| **`.midnam` (XML)** | `1 MiB` | `1 MiB` | `depth <= 16`, `nodes <= 8,192`, label `<= 64 B` UTF-8 | **Zero DTD / Zero Entities / Zero Network:** reject `<!DOCTYPE`, `<!ENTITY`, `SYSTEM`, `PUBLIC` before tokenizing (blocks XXE & Billion Laughs) |
| **`.zss` / `.preset` / `touchcalibration`** | `.zss <= 2 MiB`, `.preset <= 16 MiB`, `touchcal <= 4 KiB` | Same | JSON `depth <= 16`, `chains <= 16`, `slots <= 16`, strict type checks (no coercion, reject `__proto__`/`constructor`) | `touchcal`: `\|rawL - rawR\| >= 200`, `\|rawT - rawB\| >= 200`, `[0..1023]`, fallback `940/72/87/866`, clamp `[0..799]×[0..479]` |

---

## 4. CLAP Plugin Sandbox & Security (`sp16-audio::clap` / `clack-host`) — Closing P0 #7 Forever

Third-party `.clap` DSOs execute native code in-process on the `1 GiB` Cortex-A9 host. Every `.clap` binary is treated as **untrusted** until verified through all six defense layers.

### 4.1 Strict ELF32 `armhf` & ISA Preflight Before `dlopen()` (Zero TOCTOU)

1. **Path & TOCTOU Closure (`CWE-22`, `CWE-59`, `CWE-367`):**
   - Resolve plugin root directories (`<usb_root>/Plugins/`, `/mnt/emmc/Plugins/`) via `fs::canonicalize()`.
   - Open `.clap` with `O_RDONLY | O_NOFOLLOW | O_CLOEXEC`; verify `fstat()` confirms regular file (`S_ISREG`), size `<= 32 MiB`, and inode unchanged across read.
   - Copy verified bytes into an anonymous **`memfd_create("sp16-clap", MFD_CLOEXEC | MFD_ALLOW_SEALING)`** (sealed `F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE`), compute SHA-256 over the sealed fd, run ELF preflight on that exact fd, and invoke `dlopen("/proc/self/fd/<fd>", RTLD_NOW | RTLD_LOCAL)`! **Zero window** for USB swap TOCTOU between scan and load.
2. **Mandatory ELF Preflight Rules (Reject Before Loading 1 Byte of Code):**
   - `e_ident[0..4] == "\x7fELF"`, `EI_CLASS == ELFCLASS32`, `EI_DATA == ELFDATA2LSB`, `e_type == ET_DYN`, `e_machine == EM_ARM (40)`.
   - **Float ABI Match (`armhf` on Linux `6.12 LTS`):** Require `e_flags & EF_ARM_ABI_FLOAT_HARD (0x0000_0400) != 0` and match host executable ABI (`host_elf()`). Unconditionally reject `softfp` (`0x0500_0002` / `0x0500_0200`), `arm64`, and `x86_64` DSOs.
   - **Cortex-A9 ISA Ceiling:** Parse `.ARM.attributes` (reject `Tag_CPU_arch > ARMv7` / ARMv8 and `Tag_FP_arch > VFPv3` / `VFPv4`), rejecting binaries containing `vfma.f32`/`vfms.f32` (`SIGILL` on Cortex-A9).
   - **Symbol Contract:** Must export defined default-visibility `clap_entry` (`STB_GLOBAL | STB_WEAK`, non-`SHN_UNDEF`). Reject DSOs exporting forbidden host allocator/interposition symbols (`malloc`, `free`, `calloc`, `realloc`, `operator new`, `operator delete`, `dlopen`, `main`).
   - **Library Hygiene (`DT_NEEDED`):** Reject X11/Wayland/GTK/Qt/Vivante/`galcore`/`libEGL-fb`/`libGLESv2-fb`, reject `GLIBC_*` symbol versions newer than `host_elf().max_glibc` (`2.36` Bookworm `armhf`).
   - **Out-of-Process Discovery Probe:** Initial scanning runs inside a disposable child helper (`sp16-clap-probe`, `RLIMIT_AS = 128 MiB`, `RLIMIT_CPU = 2 s`, `SIGALRM = 3 s`, zero hardware FDs inherited via `O_CLOEXEC` + explicit FD sweep). Crashing or hanging plugins during scan are blacklisted in cache without risking the groovebox process.

### 4.2 Immortal `ManuallyDrop` Quarantine for Wedged / Faulty DSOs

- Calling `dlclose()` on a DSO that spawned background threads, installed global destructors, registered timers, or wedged inside `deactivate()` / `destroy()` causes classic use-after-unmap `SIGSEGV` crashes on live stage.
- **Hard Rule:** `DsoHandle` stores `libloading::Library` inside **`ManuallyDrop<Library>`**. Normal ref-counted unload keeps the DSO mapped for session lifetime (`unload` disabled when plugin fails quiesce OR ever triggered a watchdog timeout / error flag).
- Quarantined DSOs:
  - Transition slot state to `PluginState::Quarantined` (hard-bypassed with `2 ms` micro-fade to silence/dry).
  - Have their virtual/resident footprint **permanently charged** against the `128 MiB` `CLAP` `MemoryBudget` ceiling so repeatedly loading broken plugins cannot exhaust `1 GiB` RAM.
  - Emit a non-fatal UI toast + log entry identifying SHA-256 prefix and reason (`timeout` / `non_finite` / `abi_rejected` / `destroy_wedged`).

### 4.3 FFI Boundary Validation, Watchdog Timeouts & Zero-Alloc RT Rules

1. **Null / Pointer / Slice / Bounds Validation at Every `extern "C"` Seam (`sp16-audio/src/clap_host.rs`):**
   - Validate every pointer returned by plugin (`clap_plugin_entry`, `clap_plugin`, `get_extension`, `params.get_info`, `audio_ports`, `state.save`) for non-null AND alignment before dereferencing inside minimal audited `unsafe` wrappers.
   - Validate `process->frames_count <= MAX_BLOCK_FRAMES (256)`, `audio_inputs_count <= MAX_PORTS (16)`, `audio_outputs_count <= MAX_PORTS (16)`, `channel_count <= 2` (or port-declared ceiling), and non-null `data32[ch]` pointers before creating Rust slices.
   - Validate all incoming C strings are bounded (`<= 256 B` labels, `<= 4,096 B` paths/URIs) with `memchr(NUL)` — **never** `CStr::from_ptr` on unbounded untrusted pointers!
   - Reject non-finite (`!is_finite()`) parameter values/ranges (`min >= max` or `NaN`/`Inf` in `min`, `max`, `default`, `automate`, `modulate`).
   - Wrap every `extern "C"` entry with **`KeepDenormalMode`** (`FPSCR.FZ | DN = 0x0300_0000`) and run `sp16_neon_scrub_nonfinite_f32()` over every plugin output buffer immediately on return.
2. **Watchdog Timeout on Plugin `init()` and `process()`:**
   - **`init()` / `activate()` / `state.load()`** (run strictly on Core 1 `clap-main-worker`): hard deadline **`2,000 ms`** (`init`) / **`3,000 ms`** (`state.load`, capped `<= 16 MiB` blob) monitored by supervisor thread; on overrun, mark `Quarantined` and abandon instance safely.
   - **`process()`** (Core 3 `audio-rt`, `1,451.25 µs` block budget at `64` frames @ `44.1 kHz`): per-instance **non-blocking atomic entry/exit timestamp**:
     - Track `consecutive_overruns` (`> 80%` block budget) and `total_nan_events`.
     - If `3` consecutive blocks overrun budget **OR** a single block stalls **`> 10 ms`** (detected by `Core 0` supervisor watching `AtomicU64 in_flight_since_ns` + `in_flight_plugin_id`): immediately flag `bypass_atomic = true` (audio thread skips plugin on next entry and fades dry/silent cleanly; if stuck indefinitely inside `process()`, `sp16-wdog` resets safely only if CPU itself locks up).
     - After `5` `non_finite` output blocks in a `1 s` window: auto-bypass + log + toast `PLUGIN BYPASSED (NaN/Inf)`.
3. **Zero Audio-Thread Allocations or Locks:**
   - Under `#[cfg(feature = "rt-audit")]` / tests, `RtAllocGuard` **panics immediately** if any Rust allocation occurs while `IN_RT_TICK` TLS flag is `true`.
   - Zero `Mutex`, `RwLock`, `Condvar`, file I/O, or socket calls inside `sp16-audio::clap` RT adapter paths; all parameter/preset/state updates cross lock-free SPSC rings with `grace >= 2` blocks before retire (`RetireQueue`).
4. **Path Traversal & Symlink-Escape Jail for Presets / Samples / Imports:**
   - Host callbacks (`preset-load`, `clap.state`) resolve paths strictly via `realpath_jail(allowed_roots, user_rel)`:
     - Authorized roots ONLY: `<$BOOTMENU_STICK>/Presets/Plugins/<sha256>/`, `<$BOOTMENU_STICK>/Presets/FX/<effect>/`, `<$BOOTMENU_STICK>/Plugins/`, `<$HOME>/plugin-session/`, `<bundle>/plugins/`.
     - Reject absolute paths escaping roots, `..` components, NUL bytes, symlinks pointing outside roots (`O_NOFOLLOW` on leaf + `canonicalize` prefix check on parent using `Path::starts_with`, never raw string prefix!).

---

## 5. STRIDE / CWE Threat Table (`TM-V3-01..12`), `INV-FW-03` Clean-Room & Verification Gates

### 5.1 Master STRIDE / CWE Threat Matrix (`TM-V3-01 .. TM-V3-12`)

| ID | STRIDE | CWE | Surface / Crate | Attack Vector / Failure Scenario | Severity (CVSS v3.1) | Binding Control & Verification Gate |
| :--- | :--- | :--- | :--- | :--- | :---: | :--- |
| **`TM-V3-01`** | Tampering / DoS | `CWE-284`, `CWE-269` | `sp16-hal-sys`, `sp16-app::hw::path_guard` | Opening/writing `/dev/mtd*`, `/dev/ubi*`, raw `/dev/mmcblk0`, `boot0/1`, `/dev/subucom_spi0.0`, `/dev/ttymxc1`, `/dev/mem`, or `/dev/watchdog` from app code or malicious preset/path. | **Critical (9.3)** | `ZERO-FLASH` prefix + `fstat()` `(major, minor)` denylist + `O_NOFOLLOW`; `sp16-wdog` sole `/dev/watchdog` owner. **Gate:** `VG-HW-01`, `sp16_safety_preflight`. |
| **`TM-V3-02`** | DoS / HW Damage | `CWE-20`, `CWE-682` | `sp16-hal-sys`, `sp16-app::hw::panel` | Panel RGB LED byte `> 74`, dim outside `1..4`, missing `0xAA` sync marker, bogus `RX[62]` power read, missing `XREADY2` gate (`1.01 s` blackout blocks), or Core 2 `FIFO 90` busy loop starving scheduler/timers. | **High (8.1)** | Private-field `LedLevel(0..74)` / `DimLevel(1..4)`, `seal()` CRC-16/X-25, `XREADY2` primed gate, mandatory `3 ms` bounded sleep on Core 2 `FIFO 90`, `RX[5]` bit 4 debounce. **Gate:** `VG-HW-02`, unit + HIL panel test. |
| **`TM-V3-03`** | Tampering / Audio HW | `CWE-682`, `CWE-269` | `sp16-hal-sys`, `sp16-app::hw::dsf` | `GPIO5_IO05` (`SEL_xDSF_THRU`) driven `1` (`ERR-11` unverified routing), `DAC7811` out of `[4..3276]` or missing `0x1000` MSB control nibble on `6.12` `spidev`, missing `50 ms` slew, or `fabs()` in ping correlation masking `180°` inversion (`RED-01`). | **High (7.6)** | `GPIO_V2` named line held `0` (no setter), `Dac7811Code::to_be_wire()`, LUT `0x0085d450` + `50 ms` IIR slew, signed ping corr, `-ret` negate, `0.5`/`2.1672`. **Gate:** `VG-HW-03`. |
| **`TM-V3-04`** | DoS / RT Stall & NaN | `CWE-400`, `CWE-682`, `CWE-754` | `sp16-audio::rt`, `sp16-dsp` (`sp16-neon`) | Spawning RT thread bypassing `FPSCR.FZ\|DN` (`0x0300_0000`, P0-3 repeat), `mlockall(MCL_FUTURE)` (`ERR-12`), `snd_pcm_link()` or master-first ALSA close (`RED-09`), or ARMv7 `vmax.f32`/`vmin.f32` propagating `NaN` into DAC. | **High (8.2)** | Sole `spawn_rt_thread()` (`clippy::disallowed_methods`), `MCL_CURRENT` only, card-name open, `Drop` slave-first `CodecGroup`, branchless `0x7F80_0000` NEON sanitizer. **Gate:** `VG-RT-01`, `qemu-arm` NaN test. |
| **`TM-V3-05`** | DoS / Speaker Pop / Hung Reboot | `CWE-459`, `CWE-362`, `CWE-755` | `sp16-app::hw::crash_guard` | `SIGSEGV`/`SIGABRT`/`SIGFPE`/`SIGBUS`/`SIGTERM` or Rust panic inside `Mutex` or stack overflow causing speaker pop, hung `imx-drm` master (`reap_app()` stall), lost crash telemetry across `ramoops` wipe, or unintended `TX[103]` power cut. | **High (7.8)** | `panic = "abort"`, `sigaltstack(64 KiB)`, async-signal-safe `.rodata` `TX_HARD_MUTE_FRAME` (`TX[102]=1`, `TX[103]=0`), `DRM_IOCTL_DROP_MASTER`, `/run/sp16-crash.log < 64 KiB`, `<= 512 B` `STDERR` line. **Gate:** `VG-CRASH-01`. |
| **`TM-V3-06`** | Tampering / Data Loss | `CWE-362`, `CWE-404`, `CWE-755` | `sp16-model::store::AtomicFs` | FAT32 power cut mid-rename leaving duplicate cluster chains (P0 #2), deleting `.orphan-*` freeing live clusters, `rack-01.cbor` vs `scene-01.cbor` split-brain shadow, `carry_over()` before `recover()`, or writing eMMC `< 256 MiB` / `ro` mount. | **Critical (8.7)** | 6-phase `B.commit` WAL + `fsync(file+dir)`, pre-read `recover()` before `carry_over()`, rename-only orphan preserve, ban `rack-*.cbor`, `H-9` `256 MiB` floor, `mountinfo` `,ro,` guard. **Gate:** `VG-FS-01` (fault-injection). |
| **`TM-V3-07`** | Tampering / FAT32 Corruption | `CWE-362`, `CWE-284` | `sp16-app::storage_lease`, `sp16-model::store` | Switching USB-B `S1R72V27` to Mass Storage while eMMC/session mounted (or exporting raw `/dev/mmcblk0` LBA `0..15`), or pulling USB-A stick before `umount2()` completes (`USB STOP` `RX[5] bit 6`). | **High (8.0)** | `StorageLease` FSM, refuse session volume / raw `mmcblk0` / `configured` host / active transport, zero lazy unmount (`MNT_DETACH` banned). **Gate:** `VG-FS-02`. |
| **`TM-V3-08`** | DoS / OOM Kill | `CWE-400`, `CWE-190`, `CWE-770` | `sp16-core::memory::MemoryBudget` | Concurrent sample loads racing past `1 GiB` (Flaw #8), `.prj`/`vltrgzip`/`.flac`/CBOR zip bombs, `O(n²)` CBOR duplicate-key stall, or rogue `.clap` heap exhausting `0`-swap DDR3 mid-set. | **Critical (8.5)** | Exact `832 MiB` app / `192 MiB` OS atomic CAS `MemoryBudget` (`SamplePool 448`, `CLAP 128`, `Undo 64`, `FX 64`, `Parse 64`, `UI 32`, `Core 32 MiB`), `checked_mul`, `statm` drift guard, hard parser caps. **Gate:** `VG-OOM-01` (fuzzing). |
| **`TM-V3-09`** | Elevation / Memory Safety | `CWE-114`, `CWE-367`, `CWE-704`, `CWE-829` | `sp16-audio::clap::preflight` | Loading `softfp`/`arm64`/`VFPv4` `.clap`, TOCTOU USB swap between scan and `dlopen()` (P0 #7), symbol interposition (`malloc`), or `dlclose()` UAF on active plugin thread. | **Critical (9.0)** | `O_NOFOLLOW` + sealed `memfd_create` + SHA-256 + ELF32 `armhf`/VFPv3-D32/`clap_entry`/`DT_NEEDED` preflight + out-of-process `sp16-clap-probe` + immortal `ManuallyDrop` quarantine charged to `128 MiB`. **Gate:** `VG-CLAP-01`, Miri/ASan. |
| **`TM-V3-10`** | DoS / Memory Corruption | `CWE-119`, `CWE-476`, `CWE-835` | `sp16-audio::clap_host` | Plugin passing null/unaligned pointers, out-of-bounds `frames_count`/`portIndex`, unterminated C strings, clearing `FPSCR.FZ\|DN`, returning `NaN`/`Inf`, allocating on RT thread, or hanging inside `init()`/`process()`. | **High (8.3)** | Audited `unsafe` FFI wrapper validation, `memchr(NUL)`, `KeepDenormalMode`, `sp16-neon` scrub, `RtAllocGuard`, `2 s`/`3 s` worker watchdog, `3`-overrun / `10 ms` / `5`-NaN auto-bypass. **Gate:** `VG-CLAP-02`, TSan/ASan/Miri. |
| **`TM-V3-11`** | Tampering / Path Traversal | `CWE-22`, `CWE-59`, `CWE-611`, `CWE-843` | `sp16-audio::clap`, `sp16-model` | `../` or escaping symlinks in `.clap` presets, `.sixteen` `relativePath`, `B.commit`, or `StockZip`; XML XXE/Billion Laughs in `.midnam`; JSON/CBOR Type Juggling (`__proto__`, `Array`/`Bool`/`NaN`); `std::clamp(NaN)`. | **High (8.4)** | `realpath_jail` (`Path::starts_with` + `O_NOFOLLOW`), DTD/ENTITY-ban XML parser, strict typed schema decoders, `finite_clamp()`. **Gate:** `VG-SEC-01`, fuzzing suite. |
| **`TM-V3-12`** | Spoofing / Info Leak / Supply Chain | `CWE-200`, `CWE-290`, `CWE-312`, `CWE-1395` | `sp16-app::net`, Repo/CI | Pro DJ Link UDP `50000–50002` flood/spoofed BPM (`NaN`/`240`), accidental open TCP admin port in `STAGE_LOCK`, `INV-FW-03` leaks (keys, RFC 1918 IPs, host paths), vulnerable Rust crates, or banned `GPLv2-only`/legacy deps. | **High (7.5)** | `Core 0 SCHED_OTHER`, `AF_INET` `O_NONBLOCK`, `SO_RCVBUF=64 KiB`, `<=200 pkt/5 ms`, `SYNC_GUARD` (`BPM [40..220]`, `<=±15%`), `STAGE_LOCK=ON`, `INV-FW-03` scanner, `cargo audit` + `cargo deny`. **Gate:** `VG-SEC-02`. |

### 5.2 `INV-FW-03` Clean-Room Secret & Privacy Hygiene

Mandatory across **every** source file, doc, test fixture, log line, crash report, and release artifact in `labestiaroot/sp16live`:
- **ZERO** literal `dm-crypt` key filenames, hex/Base64 key material, or unit key derivations.
- **ZERO** private RFC 1918 IPv4 addresses (`10.x`, `172.16-31.x`, `192.168.x`) — parameterize as `${SP16_IP}` (only RFC 3927 link-local `169.254.16.16/16` permitted).
- **ZERO** developer host absolute paths (`C:\...`, `/home/<user>/...`, `/Users/<user>/...`) — use `${WORKSPACE_ROOT}`, `${CARGO_TARGET_DIR}`, and Rust `--remap-path-prefix=${WORKSPACE_ROOT}=/src`.
- **ZERO** real hardware MAC addresses, OCOTP fuse serials, or embedded proprietary stock firmware/asset blobs (`EP085_Main_R`, `skin16`, `.UPD`, `.sqfs`).
- **ZERO** references to deprecated legacy project names (canonical names only: **SP16:LIVE**, **DriftOS**, **Ember16 / sp16-app**).

### 5.3 Mandatory Verification Gates (CI + Out-of-Tree `$HOME/builds/sp16live/`)

**ALL** native builds, ASan/TSan/Miri runs, `qemu-arm` tests, and L4 mutation sandboxes execute out-of-tree under `$HOME/builds/...` with `ulimit -c 0`:

| Gate ID | Mandatory Command / Harness | Pass Criterion (`100%` Blocking) |
| :--- | :--- | :--- |
| **`VG-SEC-02a` (`cargo audit`)** | `cargo audit --deny warnings` | `0` known CVEs / RUSTSEC advisories across `Cargo.lock` |
| **`VG-SEC-02b` (`cargo deny`)** | `cargo deny check advisories bans licenses sources` | `0` banned crates, `0` disallowed licenses (`AGPL-3.0-only` repository compatible with `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0` only; zero incompatible proprietary/GPLv2-only contamination) |
| **`VG-HW-01` (`sp16_safety_preflight`)** | Hardware safety scanner (`H-05`, `ERR-11`, `ERR-12`, `INV-MS-BL`, `INV-MS-WDG`, `CDC-SPI-32`, `RED-09`, `ZERO-FLASH`, `INV-FW-03`) on **every** C11 file in `native/sp16-hal` / `native/sp16-neon` / FFI shims | `verdict: "PASS"`, `criticalCount: 0`, `highCount: 0`, `mediumCount: 0` |
| **`VG-RT-01` (Lint + ARMv7 NEON NaN)** | `cargo clippy --workspace --all-targets -- -D warnings` + `ulimit -c 0 && qemu-arm` `sp16-neon` NaN-safe clamp test | `0` disallowed `std::thread::spawn`/`MNT_DETACH`/`dlclose` calls; **bit-exact** parity on `qNaN`, `sNaN`, `-qNaN`, `±Inf`, subnormals, `±0.0`, `±1e38` |
| **`VG-CLAP-01/02` (ASan / TSan / Miri)** | `ulimit -c 0` + ASan/TSan/Miri suites across `sp16-audio` (`clap`), `sp16-hal-sys`, `sp16-dsp`, and `sp16-core` (`MemoryBudget`) | `0` ASan/LSan/UBSan findings, `0` TSan data races across SPSC/`MemoryBudget`/`KeepDenormalMode`/`ManuallyDrop` quarantine, `0` Miri UB across safe+unsafe FFI seams |
| **`VG-CRASH-01` (Crash Guard Fault Test)** | Spawn sandboxed `sp16live --test-fault={segv,abrt,fpe,bus,term,panic,stackoverflow}` against mock `spidev` + mock DRM fd | Mock receives CRC-valid `TX_HARD_MUTE_FRAME` (`TX[102]=1`, `TX[103]=0`), `DRM_IOCTL_DROP_MASTER` called, `/run/sp16-crash.log` `< 65,536 B`, `STDERR` summary `<= 512 B`, exit code `128+sig` / `101`, total latency `< 50 ms`, `0` heap allocs |
| **`VG-FS-01/02` (Power-Cut Fault Injection)** | Loopback `vfat` image + `AtomicFs` fault hooks (`Crash`, `Torn`, `SyncFail`, `EIO`, `EROFS`, `ENOSPC`) at **every** phase `1..6` + `rack-01.cbor` shadow test + symlink-escape test + `StorageLease` test | `100%` of injected cuts recover a CRC-32C-valid bundle `B` on pre-read `recover()` prior to `carry_over()`; **`0` cluster deletions** on torn renames (`B.orphan-*` preserved); `rack-01.cbor` + `scene-01.cbor` rejected; `fsck.fat -n` clean post-non-torn cuts |
| **`VG-OOM-01` (OOM & Parser Fuzzing)** | `cargo-fuzz` / `proptest` (`>= 10,000` hostile cases per parser: CBOR, `.prj`/`vltrgzip`, `StockZip`, `.flac`, `.wav`, `.midnam`, `.zss`, `touchcalibration`) + concurrent `SamplePool` / `CLAP` oversubscription race stress (`16` threads) | `0` panics/OOM/UB/hangs; `MemoryBudget::global_used()` never exceeds `872,415,232 B` (`832 MiB`); `SamplePool` never exceeds `469,762,048 B` (`448 MiB`); `Import` never exceeds `67,108,864 B` (`64 MiB`) |
| **`VG-HW-02/03` (HIL / Pre-Merge Hardware)** | `sp16-app-init.sh` `selftest-init612.sh` + live `6.12` unit check: panel `XREADY2` (`0` blackout blocks), `POWER` `RX[5] bit 4`, `GPIO_V2` `SEL_xDSF_THRU==0`, `DAC7811` `[4..3276]` MSB frame, `44,099.86 Hz` `0` XRUNs (`64×2`/`48×2`), `RED-09` teardown, `/run/sp16-next` round-trip | `100%` pass; `0` kernel Oops/BUG/hung-task in `dmesg`; `25–39 s` clean `menu` round-trip |
| **`VG-SEC-01` (`INV-FW-03` & Naming Gate)** | Clean-room regex/AST scan across tree, git diff, and built binary (checking `--remap-path-prefix` stripped host paths) | `0` RFC 1918 IPs, `0` key filenames/bytes, `0` host paths, `0` legacy names, `0` stock blobs |

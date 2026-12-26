# Live Hardware Megasonda Telemetry (`D1..D8`) & Safe Probe Protocol

> **Epistemic Taxonomy (`ADR-022`):** All measurements in this document are `[OBSERVED-HW-LIVE]` captured directly on physical Pioneer DJ TORAIZ SP-16 hardware running stock firmware **`v1.60` (`Rev.6550`)** via **`Megasonda`** (`D1..D8` audit) and **`--dsi-probe`** (single-process Prophet-6 analog filter loop probe), with static/schematic cross-checks marked `[OBSERVED-FW-STATIC]` / `[OBSERVED-SCHEMATIC]`.

---

## 1. Ratification Summary (`45 CONFIRMED / 1 DRIFT / 0 NEWLY_OBSERVED / 0 UNVERIFIED`)

`[OBSERVED-HW-LIVE]` Across `46` structured hardware-vs-specification probes spanning domains **`D1..D8`**, **`45` checks are `CONFIRMED`** and **`1` check is `DRIFT`** (`D3_AK4452_0_S24LE`):

| Domain | Scope | Total | `CONFIRMED` | `DRIFT` | Probe IDs Verified |
| :---: | :--- | :---: | :---: | :---: | :--- |
| **`D1`** | Kernel, SoC, RAM, Thermal, Clocks, IRQs | 10 | 10 | 0 | `D1_CONFIG_GZ`, `D1_CPUFREQ`, `D1_CPU_MEM`, `D1_DEBUGFS_CLOCK`, `D1_DEBUGFS_GPIO`, `D1_IRQ_AFFINITY`, `D1_KALLSYMS`, `D1_SYSCTL`, `D1_THERMAL`, `D1_UNAME` |
| **`D2`** | `EP085_Main_R` Runtime, `.bss`, `chrt` | 5 | 5 | 0 | `D2_EP085_BSS`, `D2_EP085_CHRT`, `D2_EP085_PID`, `D2_EP085_PROC`, `D2_TMP_REV` |
| **`D3`** | Triple-SSI ALSA & Prophet-6 Loopback | 5 | 4 | **1** | `D3_AK4452_0_S24LE` (`DRIFT`), `D3_AK4458_TDM256`, `D3_ALSA_CARDS`, `D3_DSI_LOOPBACK_XCORR`, `D3_PERIOD_SWEEP` |
| **`D4`** | I2C, PMIC, GPIO `H-05`, SPI, CDC, DAC | 8 | 8 | 0 | `D4_H05_GUARD`, `D4_I2C_PFUZE100`, `D4_I2C_UEVENTS`, `D4_INPUT_DEVICES`, `D4_REGULATORS`, `D4_cdc-probe`, `D4_dac-probe`, `D4_spi-probe` |
| **`D5`** | Display Dual FB, Backlight, `galcore`, X11 | 6 | 6 | 0 | `D5_FB_PROBE_fb0`, `D5_FB_PROBE_fb1`, `D5_GALCORE`, `D5_XFBDEV`, `D5_fb0_SYSFS`, `D5_fb1_SYSFS` |
| **`D6`** | RT Timer Jitter, DDR3, VFP FTZ, `ulimit` | 2 | 2 | 0 | `D6_RT_BENCH`, `D6_ULIMIT` |
| **`D7`** | Rootfs Integrity & `skin16` Asset Count | 3 | 3 | 0 | `D7_PDJ_SHA256`, `D7_ROOTFS_LIBS`, `D7_SKIN16_COUNT` |
| **`D8`** | eMMC, `tmpfs`, USB, `eth0`, RTC, MTD | 7 | 7 | 0 | `D8_EMMC_META`, `D8_FW_PRINTENV`, `D8_MOUNTS_MTD`, `D8_NETWORK`, `D8_RTC0`, `D8_THROUGHPUT_BENCH`, `D8_USB_TOPOLOGY` |
| **Total** | **All Domains (`D1..D8`)** | **46** | **45** | **1** | Clean-room verified (`errorCount: 0`, `keyLeaks: 0`) |

### Ratified Drift Explanation (`D3_AK4452_0_S24LE` / `ERR-04`)

- **Expected:** `2ch S24_LE -6dB rc=0` playback test on `hw:ak4452audio,0` (`IC6600 AK4452AN/VN` Headphone DAC).
- **Observed (`[OBSERVED-HW-LIVE]`):** `aplay` returned `rc=1` (`Sample format non available`) when fed a 32-bit `WAVE_FORMAT_EXTENSIBLE` WAV container reported by stock `aplay` as `S32_LE`.
- **Root Cause & Resolution:** Live `IC6600 AK4452` / `IC5203 AK5386VT` hardware natively accepts **`S16_LE`**, **`S24_LE`** (24-bit), and **`S20_3LE`** when opened with raw `-f S24_LE` or `SNDRV_PCM_IOCTL_HW_PARAMS`, and rejects 32-bit `S32_LE` containers (`MUSL-TRAP-04`).

---

## 2. Domain-by-Domain Telemetry (`D1..D8`)

### 2.1 `D1`: Kernel, SoC & `16` `debugfs` Clock Tree Nodes

`[OBSERVED-HW-LIVE]`
- **Kernel:** `Linux freescale 3.0.101-2790-gc248ed7 #4 SMP PREEMPT Wed Sep 25 10:28:00 JST 2019 armv7l GNU/Linux` (`39,409` `kallsyms` lines).
- **CPU & Scaling:** 4x ARMv7 Cortex-A9 (`0xc09` rev 10), `996,000 kHz` (`performance` governor; available frequencies `996000`, `792000`, `396000 kHz`; BogoMIPS `1975.42`, `1988.29`, `1988.29`, `1988.29`).
- **Memory & Thermal:** `MemTotal = 1,016,612 kB`, `MemFree = 677,344 kB`, `SwapTotal = 0 kB`; `thermal_zone0` (`anatoptz`) = `39 °C`.

#### All `16` `debugfs` Clock Tree Nodes (`/sys/kernel/debug/clock`)

| # | Clock Node | Parent | `useCount` | Rate (`Hz`) | Notes |
| :---: | :--- | :--- | :---: | :---: | :--- |
| `1` | `osc_clk` | `null` | `6` | `24,000,000` | Primary 24 MHz crystal |
| `2` | `cpu_clk` | `pll1_sw_clk` | `1` | `996,000,000` | Quad Cortex-A9 CPU clock |
| `3` | `anaclk_1` | `null` | `1` | `22,579,200` | External `IC3502 CY2302SXI-1` input (`CLK1_P` pin `D7`) |
| `4` | `pll4_audio_main_clk` | `anaclk_1` | `6` | `22,579,200` | `512 x 44,100 Hz` master audio PLL |
| `5` | `ssi1_clk` | `pll4_audio_main_clk` | `1` | `22,579,200` | `AUD4` (`AK4458VN` TDM256) |
| `6` | `ssi2_clk` | `pll4_audio_main_clk` | `1` | `22,579,200` | `AUD5` (`AK4452` 0x12 + `AK5386VT`, I2S clock master) |
| `7` | `ssi3_clk` | `pll4_audio_main_clk` | `1` | `22,579,200` | `AUD6` (`AK4452` 0x13 + `AK5386VT`, I2S clock slave) |
| `8` | `pll2_528_bus_main_clk` | `osc_clk` | `2` | `528,000,000` | System bus PLL (`ipg_clk = 66 MHz`) |
| `9` | `mmdc_ch0_axi_clk` | `periph_clk` | `8` | `528,000,000` | DDR3 memory controller (`IC2300`/`IC2301`) |
| `10` | `axi_clk` | `periph_clk` | `2` | `264,000,000` | Internal AXI fabric |
| `11` | `ahb_clk` | `periph_clk` | `5` | `132,000,000` | AHB peripheral bus |
| `12` | `sdma_clk` | `ahb_clk` | `5` | `132,000,000` | Smart DMA engine |
| `13` | `usdhc3_clk` | `pll2_pfd_400M` | `1` | `198,000,000` | 8-bit eMMC (`IC3800`) |
| `14` | `ipu1_pixel_clk_0` | `ipu1_di_clk_0` | `1` | `33,000,000` | Derived from `pll5_video_main_clk = 231 MHz` |
| `15` | `uart_clk` | `pll3_80M` | `2` | `80,000,000` | `UART1` debug & `UART2` DIN MIDI |
| `16` | `ecspi0_clk` | `pll3_60M` | `0` | `60,000,000` | `ecspi0..ecspi4` SPI master clock (`enet_clk = 50 MHz`, `pwm_clk_1 = 22 MHz`) |

### 2.2 `D2`: `EP085_Main_R` Runtime & All `32` `chrt` Threads

`[OBSERVED-HW-LIVE]` Observed process `EP085_Main_R` (`PID 13942`), `/tmp` revision files (`subucom1 = Rev.5187`, `subucom2 = Rev.3671`, `system = Rev.6548` on firmware `6550`), and `.bss` singletons (`app = 0x00f6e644`, `desktop = 0x00f6eb24`, `inputMgr = 0x00f6e380`, `outputMgr = 0x00f6e430`, `spiImpl = 0x00f62bd4`, `xDisplay = 0x00f6e684`, expected vtable `0x00ab5e10`).

**Policy Breakdown (`32` threads total):** **`7` `SCHED_FIFO`**, **`19` `SCHED_RR`**, **`6` `SCHED_OTHER`**:

| TID | Thread Name | Policy | Priority | Functional Role |
| :---: | :--- | :--- | :---: | :--- |
| `13942` | `EP085_Main_R` | `SCHED_OTHER` | `0` | Main process thread — non-RT application & project management |
| `13944` | `AudioSrcHelper0` | `SCHED_OTHER` | `0` | Non-RT audio source helper |
| `13960` | `FlashWriter` | `SCHED_RR` | `10` | Persistent NAND/eMMC saves & background writes |
| `13962` | `UIThread` | `SCHED_FIFO` | `99` | Real-time UI & panel message loop |
| `13963` | `UIThreadTimer` | `SCHED_FIFO` | `99` | Real-time UI/panel timer |
| `13964` | `Juce ALSA` | `SCHED_FIFO` | `99` | Primary ALSA playback callback (`AK4458VN` / `AK4452`) |
| `13965` | `ALSAInput` | `SCHED_FIFO` | `99` | ALSA capture callback #1 (`IC5203 AK5386VT`) |
| `13966` | `ALSAInput` | `SCHED_FIFO` | `99` | ALSA capture callback #2 (`IC6001 AK5386VT` DSF Return) |
| `13970` | `ProjectManager` | `SCHED_OTHER` | `0` | Non-RT project loading/saving |
| `13971` | `AudioWorkerSC3` | `SCHED_FIFO` | `99` | Multicore audio DSP worker (Core 3) |
| `13972` | `AudioWorkerSC4` | `SCHED_FIFO` | `99` | Multicore audio DSP worker (Core 4) |
| `13973` | `ClientSocket` | `SCHED_RR` | `50` | Network socket worker #1 |
| `13974` | `ClientSocket` | `SCHED_RR` | `50` | Network socket worker #2 |
| `13975` | `Autoip` | `SCHED_RR` | `10` | Link-local IPv4 AutoIP state machine |
| `13976` | `NetworkManager` | `SCHED_RR` | `50` | Ethernet `eth0` network orchestration |
| `13977` | `autoip_recv_arp` | `SCHED_RR` | `10` | ARP probe receiver for AutoIP |
| `13978` | `SharedThread1` | `SCHED_OTHER` | `0` | General shared non-RT worker |
| `13979` | `SampAdjDMgr` | `SCHED_RR` | `10` | Sample pool & adjustment manager |
| `13980` | `AudioEditor` | `SCHED_OTHER` | `0` | Non-RT waveform editing worker |
| `13981` | `JuceMIDIInput` | `SCHED_RR` | `99` | Real-time DIN & USB MIDI ingestion |
| `13988` | `AudioRenderer` | `SCHED_RR` | `79` | Offline / bounce audio rendering |
| `13990` | `PowerManager` | `SCHED_RR` | `10` | Standby switch & `TX[103]` ACK supervisor |
| `13991` | `thumb cache` | `SCHED_RR` | `20` | UI asset / waveform thumbnail caching |
| `14449` | `sample preview` | `SCHED_RR` | `30` | Browser auditioning worker |
| `14450` | `RenderAudioJob` | `SCHED_OTHER` | `0` | Non-RT background audio render job |
| `14635` | `UsbMountManager` | `SCHED_RR` | `74` | USB hotplug mount supervision |
| `14637` | `UsbCautionMng` | `SCHED_RR` | `74` | USB safe-eject caution supervision |
| `14638` | `UsbStorage` | `SCHED_RR` | `50` | USB mass-storage orchestration |
| `14639` | `Juce Timer` | `SCHED_RR` | `69` | Non-UI application timers |
| `14932` | `UDP_server` | `SCHED_RR` | `30` | Pro DJ Link UDP transport thread #1 |
| `15732` | `UDP_server` | `SCHED_RR` | `30` | Pro DJ Link UDP transport thread #2 |
| `15734` | `UDP_server` | `SCHED_RR` | `30` | Pro DJ Link UDP transport thread #3 |

### 2.3 `D3`: Triple-SSI Audio & Prophet-6 `--dsi-probe`

`[OBSERVED-HW-LIVE]`
- **ALSA Cards:** `0: ak4458audio` (`pcmC0D0p`), `1: ak4452audio` (`pcmC1D0p/c` HP Out & Line In, `pcmC1D1p/c` DSF Send & Return), `2: gmidi` (`PIONEER DJ TSP-16 MIDI`), `3: snddinmidi` (`DIN MIDI`).
- **`AK4458VN` TDM256:** `16ch S16_LE @ 44,100 Hz` (`S24_LE` rejected `-EINVAL`); active even slots: **`12/14` Main Out**, `8/10` Out 3/4, `4/6` Out 5/6, `0/2` Out 7/8.
- **Period Sweep (`period=512..32`, `buffer=1536..96`):** `aplayRc = 0` and `arecordRc = 0` across all 5 tested period sizes (`512`, `256`, `128`, `64`, `32`).
- **Kernel Erratum (`imx-ssi.c:371-392`, `:384` & `imx-ak4452.c:58-84`, `ERR-09`):** Opening or tearing down `SSI1` (`pcmC1D0p` master) and `SSI2` (`pcmC1D1p/c`) from separate processes freezes the kernel. Single-process `--dsi-probe` (`44.1 kHz S24_LE`, `period=256`, `buffer=768`) achieves `0` XRUNs (`txEagain=0`, `rxEagain=1835`).
- **Prophet-6 Physical Measurements (`--dsi-probe`):**
  - `thruChirp` (`GPIO133=1` bypass): `802` samples (`18.186 ms`) RT lag, `290` (`6.576 ms`) hw+tick, **`-61.605 dB`** THRU isolation, `180°` inverted.
  - `filterClick` (`GPIO133=0` insert): `804` samples (`18.231 ms`) RT lag, **`292` samples (`6.621 ms`)** hw+tick, **`36` samples (`0.816 ms`)** net DAC+Analog+ADC latency, **`180°` phase inversion** (corr `-0.978413`), **`-0.587 dB`** passband insertion loss.
  - `hpfCvSweep` (`440 Hz`, `DAC7811` `4..3276`): **`43.403 dB`** max RMS attenuation; fundamental drops `-52.147 dB` (`-14.497 dBFS` at code `4` -> `-66.644 dBFS` at code `3276`); THD rises from `0.0154%` to `3.306%`.
  - `driveLimiterSweep` (`440 Hz`, `DAC=4`, `LMT=1` vs `LMT=0`): At `-1 dBFS`, `LMT=1` measures `1.1264%` THD vs `LMT=0` at `1.1927%` THD (analog limiter knee sits above `-1 dBFS`).

### 2.4 `D4`–`D8`: SPI/I2C/GPIO, Display/GPU, RT/VFP, Rootfs & Storage/Network

`[OBSERVED-HW-LIVE]`
- **`D4` Peripherals & PMIC:**
  - `i2c-0`: `0-0010 ak4458`, `0-0012 ak4452`, `0-0013 ak4452`. `i2c-1`: `1-0008 pfuze100 (mc_pfuze)` exposing **`23` live regulators** (`regulator.0 dummy`, `vddpu 0.7V disabled`, `vddcore 1.475V`, `vddsoc 1.475V`, `vdd2p5 2.4V`, `vdd1p1 1.1V`, `vdd3p0 3.2V`, `vmmc 3.3V`, `SW1AB/C 1.25V`, `SW2 3.3V`, `SW3A/B 1.5V`, `SW4 3.15V`, `SWBST 5.0V`, `VSNVS 3.0V`, `VREFDDR 0.75V`, `VGEN1/2 1.5V`, `VGEN3 2.5V`, `VGEN4 1.8V`, `VGEN5 3.0V`, `VGEN6 3.3V`).
  - `/dev/input/`: Only `mice` and `uinput` (**`/dev/input/ts0` does NOT exist**).
  - `H-05` guard: Pins `{5, 93, 126, 133, 134}` masked; pin `159` (`xready2`) returns `-EFAULT` (`errno 14`) because `subucom_spi` claims it exclusively.
  - `cdc-probe`: `553,732` samples OK, `0` short reads, range `0..127`. `dac-probe`: `45` writes OK, `0` errors, range `4..3276`. `spi-probe`: `1,667` frames OK, `1` CRC error, interval `min=2290 / avg=2999.66 / p95=3002 / max=3742 us`, `TX[102]/RX[62]` HardMute verified.
- **`D5` Display & GPU:**
  - `/dev/fb0` (`DISP3 BG`): `800x480` 16bpp, `smem_len=768,000`, `59.53 Hz`, `mmap` write **`272.58 MB/s`**.
  - `/dev/fb1` (`DISP3 FG`): `240x320` 16bpp (`virtual_size=240,960`, `stride=480`, `smem_len=460,800`).
  - Backlight: `/sys/class/backlight/pwm-backlight.1/brightness = 248/248` (safe read-only); `/sys/class/backlight/backlight/brightness` triggers Kernel Oops.
  - `galcore`: **`156 MHz`**, **`16 MiB`** (`16,777,216 B` `SZ_16M`), IRQs `41/42/43` (stock `usageCount=1` on IRQ `43`); `Xfbdev` PID `1616` (`:0`).
- **`D6` RT Jitter, DDR3 & VFP FTZ:**
  - `SCHED_FIFO` active; 1 ms timer jitter (`1,000` cycles): **`p50 = 18.67 us`**, **`p95 = 63 us`**, **`p99 = 96.67 us`**, **`max = 170 us`**.
  - 16 MiB DDR3 heap: `memset = 840.17 MB/s`, `memcpy = 186.26 MB/s`.
  - VFP FTZ enabled (`FPSCR = 0x63000010`, `1,048,576 B` stack): **`106.43 MFLOPS`**.
  - `ulimit`: `lockedMemory = 64 kB`, `nofile = 1024`, `stack = 8192 kB`.
- **`D7` Rootfs & `skin16`:**
  - `pdj-sha256`: `12` verified files (`0` excluded; clean-room exclusion of symmetric `dm-crypt` volume key).
  - `skin16`: `2,000` total assets (`91` layouts + `2` auxiliary files + `1,907` PNGs).
- **`D8` Storage & Network:**
  - `IC3800` eMMC (`008G30`, `15,269,888` sectors, `7.3 GiB` usable): **`25.5 MB/s`** 4 MiB RO / **`31.2 MB/s` peak**.
  - `tmpfs` 8 MiB: `187.4 MB/s` W / `240.9 MB/s` R; USB 2 MiB: `92.2 MB/s` W / `261.6 MB/s` R.
  - `eth0` (`IC2602 LAN8720A-CP`, `${SP16_IP}`): **`100 Mb/s Full`** MII `PHYAD=1`, `10/100baseT` ONLY (**`gigabitCapable = false`**).
  - `rtc0` (`snvs_rtc`): Not battery-backed (`1970-01-01` cold boot); `16` MTD partitions (`mtd0..15`).

---

## 3. `4` `musl 1.2.5` ABI Traps on `Linux 3.0.101` (`MUSL-TRAP-01..04`)

`[OBSERVED-HW-LIVE]` Deploying modern `musl 1.2.5` static/chroot binaries against the stock `Linux 3.0.101` kernel triggers four deterministic ABI traps:

| Trap ID | Symptom | Verified Mitigation |
| :--- | :--- | :--- |
| **`MUSL-TRAP-01`** | `sched_setscheduler()` returns `ENOSYS` in `musl 1.2.5` on `Linux 3.0.101`. | Invoke `syscall(SYS_sched_setscheduler, pid, policy, &param)` directly (verified `active=true, errno=0` at `SCHED_FIFO` prio `80`). |
| **`MUSL-TRAP-02`** | `musl 1.2.5` default `pthread` stack is `128 KiB`, causing `SIGSEGV` (`rc=139`) on large DSP/TDM/SPI buffers. | Call `pthread_attr_setstacksize(&attr, 1048576)` (`>= 1 MiB`) and allocate large PCM/SPI buffers on heap or in `.bss`. |
| **`MUSL-TRAP-03`** | `musl 1.2.5` uses 64-bit `time64` `struct timespec` whereas `Linux 3.0.101` ALSA ioctls expect `time32` layout. | Avoid ALSA ioctls carrying `struct timespec` (`STATUS`, `SYNC_PTR`) or use a `time32` shim; use `HW_PARAMS`, `SW_PARAMS`, `DELAY`, `PREPARE`, `START`, `DROP`, `FORWARD`, `WRITEI_FRAMES`, `READI_FRAMES`. |
| **`MUSL-TRAP-04`** | `WAVE_FORMAT_EXTENSIBLE` WAVs are parsed as `S32_LE` (`rc=1`), and `snd_pcm_link()` across `SSI2`/`SSI3` causes stream hangs/freezes. | Use raw `S24_LE` / 24-bit `HW_PARAMS` words and never call `snd_pcm_link()`; open `pcmC1D0p` master first and `pcmC1D1p/c` unlinked in a single process. |

---

## 4. Safe Hardware Probe Protocol (`INV-MS-WDG`, `INV-MS-BL`, `H-05`)

`[OBSERVED-FW-STATIC]` `[OBSERVED-HW-LIVE]` All live diagnostics on the SP-16 must enforce these non-negotiable hardware safety invariants:

```mermaid
flowchart TD
    START["Live Diagnostic Session (Hot-Plug USB after Stock Boot)"] --> RAM["Stage binaries & logs in 128 MiB tmpfs (/tmp/bootmenu/run), NOT root /tmp (10 MiB)"]
    RAM --> STOP["Stop EP085_Main_R cleanly via SIGTERM (~81 ms); NEVER SIGSTOP / SIGABRT / SIGSEGV"]
    STOP --> PROBE["Run Read-Only / Guarded Probes"]
    PROBE --> WDG["INV-MS-WDG: NEVER open/write /dev/watchdog (NOWAYOUT=y)"]
    PROBE --> BL["INV-MS-BL: NEVER write /sys/class/backlight/* (do_DataAbort Oops)"]
    PROBE --> GPIO["H-05: NEVER read() /dev/gpiodrv pins {5, 93, 126, 133, 134}; read debugfs/gpio"]
    PROBE --> DSI["Single-process --dsi-probe for SSI1/SSI2 (avoids imx-ssi.c:384 freeze)"]
    WDG --> RESTORE["Restore EP085_Main_R in finally block & verify pidof EP085_Main_R"]
    BL --> RESTORE
    GPIO --> RESTORE
    DSI --> RESTORE
```

1. **`INV-MS-WDG` — Strict Blacklist on `/dev/watchdog`:**
   The stock kernel enables `CONFIG_WATCHDOG=y` and `CONFIG_WATCHDOG_NOWAYOUT=y`. Opening `/dev/watchdog` starts an unstoppable hardware countdown that hard-resets the unit even after `close()`. Only `stat`/`ls -l` is permitted.
2. **`INV-MS-BL` — Strict Write Ban on `/sys/class/backlight/*`:**
   Writing to `/sys/class/backlight/backlight/brightness` triggers a kernel `do_DataAbort` Oops (`NULL` pointer dereference in `backlight_store_brightness+0x44/0xcc`). Read `/sys/class/backlight/pwm-backlight.1/brightness` read-only; adjust brightness solely via SPI frames (`TX[110]` / `TX[105..107]`).
3. **`H-05` — Blacklist of `5` Write-Only Pins in `/dev/gpiodrv` (`{5, 93, 126, 133, 134}`):**
   `chardev_read()` in `gpiodrv.c` switches pin direction to `gpio_direction_input()` before reading. Reading pin `93` (`GPIO3_IO29 SABRESD_POWER_OFF`) immediately cuts main power; reading pins `5`, `126`, `133`, or `134` corrupts MIDI THRU, codec reset, DSF relay, or limiter state. Audit GPIOs passively via `/sys/kernel/debug/gpio` (`mount -t debugfs none /sys/kernel/debug`).
4. **Signal Hygiene for `EP085_Main_R`:**
   Never send `SIGSTOP` (stalls SPI timer queues), `SIGABRT`, or `SIGSEGV` (invokes `DebugSub::launchGdbserver` at `0x0056e3d4`, which formats `/dev/mtd12`). Always stop `EP085_Main_R` with clean `SIGTERM` (`~81 ms` teardown) and restore it on exit.
5. **Hot-Plug USB & `128 MiB` `tmpfs` Staging:**
   Insert diagnostic USB media **after** stock boot completes (hot-plug) because `/etc/rc.d/init.d/filesystems` mounts a `10 MiB` `rwfs` `tmpfs` over `/tmp` late in cold boot, shadowing early `udev` `/tmp` state. Stage temporary artifacts inside a dedicated `128 MiB` `tmpfs` (e.g. `/tmp/bootmenu/run`), never in root `/tmp`.

# Mainline Linux `6.12 LTS` SP-16 Ecosystem & Shared Runtime Contract

Authoritative reference for how **`SP16:LIVE v3`** (`labestiaroot/sp16live`), **`newkernel`** (`labestiaroot/newkernel`), **`DriftOS`** (`hdslave/DriftOS`), and **`Ember16 / sp16-app`** (`Tristantinus/sp16-app`) interoperate cleanly on **Mainline Linux `6.12 LTS` ONLY** under Tristan's `bootmenu` and **`BOOT-CONTRACT v0.2`**.

---

## 1. Community Ecosystem & Kernel Target Split

| Project | Repository | Role & Architecture | Target Kernel Path |
| :--- | :--- | :--- | :--- |
| **SP16:LIVE v3** | `labestiaroot/sp16live` | Pure-Rust (`16×16×16` concurrent multi-rack OS, `sp16-dsp`, `clack-host`, GLES2 `etnaviv`) | **Mainline Linux `6.12 LTS` ONLY** (`armv7-unknown-linux-gnueabihf`) |
| **DriftOS** | `hdslave/DriftOS` | Modular C++ sampler & groovebox (`src/hal/`, `src/platform/`, `hdslave/sp16plugins`, `hdslave/DriftNet`) | Stock `3.0.101` (legacy menu entry) & `6.12` via `sp16-hal` / `BOOT-CONTRACT v0.2` |
| **Ember16 / sp16-app** | `Tristantinus/sp16-app` | Lean pure-C SP-16 app (`audio.c`, `panel.c`, `gpufb.c`, `gles.c`, `threads.c`) + Tristan's `bootmenu` + `panel-612` | Stock `3.0.101` directly from `bootmenu` & `6.12` via `sp16-hal` / `panel-612` |
| **SP-16 Mainline Kernel** | `labestiaroot/newkernel` | `Linux 6.12.120-sp16` SMP PREEMPT, `kexec_ram.ko` RAM-only trampoline, `etnaviv` DRM, Triple-SSI ALSA, `sp16-wdog`, `sp16-audio-irqs` | Kernel & `initramfs` foundation (`ZERO-FLASH`) |

**Shared Design Principle:** Stock-kernel apps continue running directly under Stock Linux `3.0.101` from Tristan's `bootmenu`. All Mainline `6.12` work (`newkernel`, `sp16-hal` `6.12`-only backend, `SP16:LIVE v3`) targets **Mainline Linux `6.12 LTS` ONLY** with **zero** legacy Pioneer ioctl shims.

---

## 2. `BOOT-CONTRACT v0.2` Boot & Exit Lifecycle (`Tristan's bootmenu` + `labestiaroot/newkernel`)

```mermaid
flowchart LR
  BM["Tristan bootmenu (3.0.101)"] -->|"Select app.ini (kernel=6.12)"| KX["kexec_ram.ko (RAM-only jump)"]
  KX -->|"cmdline: sp16_app=sp16live nohz_full=3 rcu_nocbs=3"| K612["Linux 6.12.120-sp16 + /init"]
  K612 -->|"PID 1 exec"| INIT["sp16-app-init.sh"]
  INIT -->|"Launch in Bookworm chroot/ld-linux"| APP["apps/sp16live/launch.sh -> sp16live"]
  APP -->|"Write /run/sp16-next (menu | poweroff) & exit"| TEAR["Sync FAT32 + RO remount + flusheMMC + sp16-wdog SIGUSR1 (1 s WDOG1 reset)"]
  TEAR --> BM
```

### 2.1 Bundle Contract (`apps/sp16live/`)
- `apps/sp16live/app.ini`:
  ```ini
  name=SP16:LIVE v3
  description=Standalone multi-rack sampler, synth, and CLAP host (Linux 6.12 LTS)
  kernel=6.12
  exe=launch.sh
  data=sp16live
  ```
- `apps/sp16live/launch.sh`: Self-contained launcher setting `ALSA_CONFIG_PATH="${APP_DIR}/share/alsa/alsa.conf"` and `SP16LIVE_DATA_DIR="${APP_DIR}/data"`, then `exec "${APP_DIR}/lib/ld-linux-armhf.so.3" --library-path "${APP_DIR}/lib" "${APP_DIR}/sp16live" "$@"`.

### 2.2 `newkernel` Initramfs Services (`sp16-app-init.sh`, `sp16-wdog`, `sp16-audio-irqs`)
1. **`sp16-app-init.sh` (PID 1 under `sp16_app=sp16live`):**
   - Verifies the watchdog keeper (`sp16-wdog`).
   - Mounts external USB stick or internal FAT volume (`mmcblk0p1`) RW for user data/boot splash (`ZERO-FLASH`: never touches raw eMMC partitions, NAND `/dev/mtd*`, or `/dev/ubi*`).
   - Starts background networking (`sp16_ip=` immediate, DHCP attempt, `169.254.x.x` link-local fallback) without blocking app startup.
   - Parses `apps/sp16live/app.ini` and executes `launch.sh`.
   - Marks `k612.boots = 0` after `10 s` healthy uptime.
   - On app exit, reads `/run/sp16-next` (`menu` or `poweroff`), syncs & remounts FAT volumes read-only, runs `sp16-wdog --flush /dev/mmcblk0p1` (`fsync()` eMMC cache flush), and restarts cleanly via WDOG1 `1 s` timeout.
2. **`sp16-wdog` (`sp16_wdog/sp16-wdog.c`):**
   - Sole owner of `/dev/watchdog` (`CONFIG_WATCHDOG_HANDLE_BOOT_ENABLED=y`). Applications **MUST NEVER** open `/dev/watchdog`.
   - Pins a `SCHED_FIFO 99` heartbeat check across all online CPUs (`--cpu-stale 15` default). If any CPU hangs in kernel/GPU/AXI state, feeding latches off permanently and WDOG1 resets back to stock.
   - Never writes `'V'` (i.MX2 WDOG cannot be disabled once started); uses `SIGUSR1` (`1 s` timeout primary restart) and `SIGUSR2` (`60 s` teardown safety deadline).
3. **`sp16-audio-irqs` (`rt_audio/sp16-audio-irqs`):**
   - Invoked with `--apply` before audio stream startup.
   - Validates four unshared IRQs in `/proc/interrupts` (`20ec000.dma-controller` SDMA + `2028000.ssi`, `202c000.ssi`, `2030000.ssi`) and moves their `smp_affinity_list` off **Core 3** (isolated for `audio-rt` via `nohz_full=3 rcu_nocbs=3`) onto Core 1.

---

## 3. Userspace Hardware Drivers on Linux `6.12 LTS` (`panel-612` Pattern)

Both **Ember16 (`panel-612`)** and **`sp16-hal` / `sp16-hal-sys`** drive the front-panel MCU and touch strip from userspace via `spidev` + `GPIO_V2` rather than legacy `3.0.101` kernel threads:

| Subsystem | Linux `6.12` Userspace Binding | Critical Engineering Facts (`newkernel` Verified) |
| :--- | :--- | :--- |
| **Front Panel (`M1/M2` uCOM + `DSX1128` Touch)** | `/dev/spidev0.1` (`ECSPI1 CS1`, native `DISP0_DAT15` SS1) + `GPIO5_IO31` (`XREADY2`) | **SPI Mode 1**, `1.5 MHz`, **`32`-bit `swab32` words** with **`SPI_CS_WORD`** + **PIO only** (NO SDMA on `ecspi1`, otherwise SDMA causes audio XRUNs). Wait/prime **`XREADY2` (`GPIO5_IO31`)** toggle + bounded `3 ms` gap on **Core 2** (`SCHED_FIFO 90`); reduces reader CPU from `37.5%` (GPIO-CS) to `6-8%` (`0` all-zero `1 s` blocks). `TX[1..96]` clamped `0..=74`, `TX[110]` `1..=4`, `TX[119]=0xAA`, CRC-16/X-25 `[124..125]`. Power key = `RX[5] bit 4` active-LOW (`>= 50 ms`). |
| **Capacitive Touch Strip (`AD7147`)** | `/dev/spidev2.0` (`ECSPI3 CS0`) | **SPI Mode 3**, `1.5 MHz`, `32`-bit words, **1 register per CS frame** (write `(0xE000\|addr)<<16 \| data`; read `0xE400\|addr`). Never send `0x40017006UL` reset. Position `0..127` + 2-finger/big-touch flags. |
| **Prophet-6 Filter (`DAC7811` + Bypass)** | `/dev/spidev4.0` (`ECSPI5 CS0`) + `GPIO_V2` line (`SEL_xDSF_THRU`) | **SPI Mode 1**, `1.5 MHz`, MSB-first `0x1000 \| clamp(code, 4, 3276)` w/ `0x0085d450` LUT + `>= 50 ms` slew. Hold `GPIO5_IO05` (`pin 133`) at **`0`** permanently (`ERR-11`). |
| **Triple-SSI Audio** | `hw:ak4458audio,0` (`16ch S16_LE TDM256`), `hw:ak4452audio,0` (`2ch S24_LE`), `hw:ak4452audio,1` (`2ch S24_LE`) | Open strictly by ALSA card ID (`fsl-ssi` + `imx-sdma`). Never `snd_pcm_link()`, never touch `PLL4`, never run `alsactl restore`. Tear down slave-first (`RED-09`). |
| **Display & Backlight** | `imx-drm` (`card0-LVDS-1` `800×480`), `etnaviv` + `kmsro` (`GLES2`), `pwm-backlight*/brightness` | `2.07 s` DRM bring-up. NEVER read `/sys/class/backlight/backlight*` (`INV-MS-BL`). Calibrated 5-step table: `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`. |
| **CLAP Plugin Convention** | `<storage_root>/Plugins/*.clap` (`armhf` ELF32 shared libraries) | Shared convention aligned with `hdslave/sp16plugins` + `newkernel` PR #205 (`Plugins/` directory scanned out-of-process with quarantine). |

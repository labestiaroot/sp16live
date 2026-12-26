# SP-16 Silicon & Mainline Linux `6.12 LTS` Hardware Truth Reference (`SP16-HARDWARE-TRUTH-612`)

> **Document ID:** `SP16-HARDWARE-TRUTH-612` · **Status:** `FROZEN (Offline SSOT for Remote Agent Cloud)` · **Date:** `2026-12-26`  
> **Purpose:** Self-contained Pioneer DJ TORAIZ SP-16 (`TSP-16`, `QRT1001`) silicon, errata, and Mainline Linux `6.12 LTS` ([`labestiaroot/newkernel`](https://github.com/labestiaroot/newkernel), `BOOT-CONTRACT v0.2`) hardware truth reference so **Antigravity Remote Agent Cloud** sessions never depend on local PC MCP servers.  
> **Detailed Reference Atlas:** [`../reference/hardware-atlas/README.md`](../reference/hardware-atlas/README.md) · [`../reference/hal-contract/hal-contract.json`](../reference/hal-contract/hal-contract.json) · [`../reference/linux-612-ecosystem.md`](../reference/linux-612-ecosystem.md)  
> **Evidence Precedence:** `OBSERVED-HW-LIVE > OBSERVED-SCHEMATIC > OBSERVED-FW-STATIC > OBSERVED-CODE-VERIFIED > DERIVED` · **Clean-Room:** `INV-FW-03`

---

## 1. SoC, Memory, Clocks, Power Rails & Thermal Scale

| Parameter | Verified Truth | Notes / Trap Prevention |
| :--- | :--- | :--- |
| **Main Board & SoC** | `DWX3864` MAIN ASSY · NXP `MCIMX6Q5EYM10AD` (`i.MX6Quad` rev `1.5` / `TO1.5`) | `4×` ARMv7-A Cortex-A9 @ `996 MHz`, VFPv3-D32 + NEONv1 (**NOT** ARMv8; no `vmaxnm`/`vminnm`), `L1I/D` `32 KiB`/core, `L2C-310` `16-way 1 MiB` (`AUX_CTRL = 0x76470001`). |
| **DDR3 & Address Map** | `2× Samsung K4B4G1646D-BCMA` (`1 GiB` = `1,016,612 KiB` OS-visible, `0` swap) | `0x10000000..0x4FFFFFFF`, `VMSPLIT_2G` (`!HIGHMEM`). `ramoops@4ff00000` (`1 MiB`) does **not** survive `6.12 -> stock -> 6.12` round-trips; emit emergency crash summary to `/run/sp16-crash.log` + `STDERR`. |
| **PMIC & Core Rails** | `IC800` `MMPF0100F0AEP` (`PFUZE100`, I2C1 `0x08`, `GPIO7_IO13` IRQ `461`, `23` regulators) | `SW1AB = 1.25 V`, `SW1C = 1.25 V` (LDO-bypass mode, `996 MHz` fixed; `CPU_IDLE=n`, `CPU_FREQ=n` due to `ERR006687` & bypass voltage pinning). `FAULT_DET` trips at `400 ms` LOW across `8` rails. |
| **GPU Power Domain (`VDD_PU`)** | Internal anatop `PU` LDO fed from `SW1C` | `newkernel` gates `pd_pu` cleanly via PGC power-down wait (`17,212` cycles tested, wake `0.63–0.70 ms` avg). **NEVER** read `GPC PGC` (`0x020DC260+`) or powered-off GPU (`0x00130000`/`0x00134000`/`0x02204000`) / VPU (`0x02040000`) registers via `/dev/mem`. |
| **Thermal Scale (`imx_thermal`)** | `/sys/class/thermal/thermal_zone0/temp` (`anatop:tempmon`, passive policy) | Mainline `6.12` single-point formula reads **`+4.0 to +4.6 °C` higher** than stock two-point fuse scale (`43.4 °C` mainline ≈ `39.3 °C` stock). Emit UI warning at `>= 65 °C` mainline; throttle non-RT at `>= 75 °C`. |
| **NO_HZ Policy (`6.12`)** | Null syscall: `467–470 ns` (`NO_HZ_IDLE`) vs `1,837 ns` Core 3 / `753 ns` others (`NO_HZ_FULL`) | `i.MX6Q` GPT has no ARM vDSO for `clock_gettime()`. Audio RT (`Core 3`) MUST stay **`<= 7` syscalls/block** (`<= 1` `clock_gettime` + `<= 6` raw ALSA ioctls). |

---

## 2. Reconciled Errata (`QRT-ERR-01..05` & `ERR-01..12`)

| ID | Prior Claim / Trap | Reconciled Silicon Truth (`OBSERVED-HW-LIVE` / `QRT1001`) |
| :--- | :--- | :--- |
| **`QRT-ERR-01` / `ERR-08`** | Manual diagram labels DIN MIDI as `UART3` | Actual SoC port is **`UART2`** (`0x021E8000`, pins `R3/R5`, `31,250` baud), `IC3203 TLP2368`, `IC3201 THRU`, `GPIO1_IO05 MIDI_PASS`. |
| **`QRT-ERR-02`** | Manual diagram labels LCD as `LVDS1` | LCD uses **`LVDS0`** (`U2/U1/U4/U3/V2/V1/V4/V3`); `LVDS1` is unused. |
| **`H-05`** | Reading `/dev/gpiodrv` inspects pin state | Stock `gpiodrv_read()` switches direction to input; reading **pin `93` (`GPIO3_IO29` `SABRESD_POWER_OFF`) cuts unit power immediately**. Never touch pin `93` or read `{5, 93, 126, 133, 134, 159}`. |
| **`ERR-11`** | `GPIO5_IO05` (`pin 133`, `SEL_xDSF/THRU`) = `1` is normal THRU | `pin 133 = 0` is normal runtime (`AK4458 DRY` + `AK4452,1` Prophet-6 Send/Return); `1` engages Factory Audio Test Mode / unverified `6.12` routing. Hold **`SEL_xDSF_THRU = 0`** via `GPIO_V2`. |
| **`ERR-12`** | `mlockall(MCL_CURRENT \| MCL_FUTURE)` is safe | `MCL_FUTURE` caused `galcore` `BUG_ON` on `3.0.101` and risks OOM on `0`-swap `6.12`. Use **`mlockall(MCL_CURRENT)` ONLY**. |
| **`INV-MS-BL`** | `/sys/class/backlight/backlight*` controls LCD | Writing `/sys/class/backlight/backlight*` caused `do_DataAbort` Oops. On `6.12`, use DT-verified **`/sys/class/backlight/pwm-backlight.1/brightness`** steps **`{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`** (`19..248`). |
| **`INV-MS-WDG`** | Apps can open `/dev/watchdog` to check status | Opening `/dev/watchdog` arms an unstoppable `60 s` hardware reset (`NOWAYOUT`). **`sp16-wdog` (PID 1 child) is the SOLE owner; apps NEVER open `/dev/watchdog`.** |
| **`CDC-SPI-32`** | `0x40017006UL` resets `AD7147` cleanly | Triggers `2,000 ms` blocking stall. On `6.12` use raw `spidev` (`mode 3`, `1.5 MHz`, 1 reg/CS frame). |
| **`RED-09` / `ERR-09`** | `snd_pcm_link()` syncs SSIs cleanly | **NEVER `snd_pcm_link()`**; single-process unlinked open + strict **slave-first teardown**: `ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p`. |
| **`RED-01`** | Prophet-6 analog return has unit positive gain | Hardware return is **inverted `180°`** (`-0.978` signed corr) with `-6.72 dB` insertion loss -> apply `sendGain = 0.5f`, `returnGain = 2.1672f`, `-ret` negate, strictly signed ping corr (never `fabs()`), `36`-sample net lag metadata. |
| **`ERR-01` / `TOUCH-TS0`** | `/dev/input/ts0` or I2C touch exists | **NO `/dev/input/ts0` exists.** `DSX1128` 4-wire resistive touch comes from `M2 uCOM` over `ECSPI1 CS1` `RX[0x2C..0x2F]`. |
| **`ZERO-FLASH`** | Internal flash partitions can hold logs/configs | **NEVER** open/write `/dev/mtd*`, `/dev/mtdblock*`, `/dev/ubi*`, raw `/dev/mmcblk0`, `boot0`, `boot1`, `rpmb`, `/dev/subucom_spi0.0`, `/dev/ttymxc1`, or `/dev/mem`. |

---

## 3. Mainline Linux `6.12 LTS` Peripheral & Bus Map (`labestiaroot/newkernel`)

### 3.1 Display & GPU (`CWX4352` + `imx-drm` + `etnaviv`)
- **Nodes:** `/dev/dri/card0` (`imx-drm` LVDS0 `card0-LVDS-1`), `/dev/dri/renderD128` (`etnaviv`: `GC2000 rev 5108` 3D, `GC320` 2D, `GC355` VG).
- **Exact `CWX4352` Panel Timings (`LDB-WVGA`, SPWG 18-bit):** `800×480` active (`1056×525` total @ `59.5 Hz`), `33 MHz` pixel clock, H back/front/sync = `16 / 210 / 30`, V back/front/sync = `10 / 22 / 13`, HSYNC/VSYNC **active-LOW**, DE **active-HIGH**, negative clock edge.
- **Mesa `etnaviv` + `kmsro` Optimization:**
  - Never reuse an in-flight VBO (`3`-slot streaming VBO ring cuts GL time `5.1 -> 1.4 ms/frame`).
  - Pass `dirty_rects` to **`eglSwapBuffersWithDamageKHR`** (`1.4 -> 0.96 ms/frame`, DDR traffic `398/146 -> ~300/72 MB/s`, audio penalty `~6 µs/block`).
  - Never set `ETNA_MESA_DEBUG=perf` in release; issue `DRM_IOCTL_DROP_MASTER` on exit/crash.

### 3.2 Triple-SSI Audio & `CY2302SXI-1` Clocking (`imx-sp16`)
- **Audio Root Clock:** External `IC3502 CY2302SXI-1` gated by `GPIO7_IO12` (`CLK_CONT`) feeds **`45.1584 MHz` (`1024 fs`)** into `anaclk1` (`PLL4` powered down & bypassed -> `44,099.86 Hz` measured). **NEVER** re-rate `PLL4`, **NEVER** run `alsactl restore` (overwrites `AK4458` short-delay-sharp filter), and rely on `newkernel` patch `0006` clearing stale kexec dual-FIFO `TFEN1`/`RFEN1`/`TCH_EN` bits.
- **Shared Codec Reset:** `GPIO4_IO30` (`ADDA_xRST`, active-LOW HIGH=released) hogged output-high for all 5 converters (`IC5400 AK4458VN @ 0x10`, `IC6600 AK4452VN @ 0x12`, `IC6000 AK4452VN @ 0x13`, `IC5203 AK5386VT`, `IC6001 AK5386VT`).
- **ALSA PCM Topology (Open Strictly by Card Name — Never Card Index):**
  - **`hw:ak4458audio,0` (`SSI1`):** `16ch S16_LE TDM256` (`DSP_B`, `8` × 32-bit slots; active even pairs `12/14` = MAIN, `8/10` = OUT 3/4, `4/6` = OUT 5/6, `0/2` = OUT 7/8; each 32-bit word split across ALSA channels `2k` upper / `2k+1` lower; negate `-0.5f` mainGain).
  - **`hw:ak4452audio,0` (`SSI2`):** Clock master `2ch S24_LE` (`I2S`, `64 fs`), `PHONES` playback (negate `-0.5f`) + `LINE IN` (`IC5203`) capture.
  - **`hw:ak4452audio,1` (`SSI3`):** Slave of `SSI2` via AUDMUX (`PTCR 0x8C400800`, `AUD6` clock pads inputs — **requires `SSI2` running!**), `2ch S24_LE`, Prophet-6 `FilterSend` playback (always zero-fed when idle) + `FilterReturn` capture.

### 3.3 Front Panel MCU (`M1`/`M2`), `DSX1128` Touch, `AD7147` Strip & `DAC7811`

| Device | `6.12` Node & Bus Config | Exact Wire Protocol & Safety Clamps |
| :--- | :--- | :--- |
| **Front Panel + `DSX1128`** | `/dev/spidev0.1` (`ECSPI1` native `SS1`, `CSI0_DAT4-7` + `DISP0_DAT15`, **PIO only — NO SDMA**, `SPI_MODE_1`, `1.5 MHz`, `32`-bit `swab32` + `SPI_CS_WORD`, `128 B` @ `3 ms`, **Core 2 `FIFO 90` w/ bounded sleep**) | Prime `1` exchange at start, then gate on `GPIO5_IO31` (`XREADY2`) toggle (`100 µs × 11` max). `TX[0]=0x02`, `RX[0]=0x01`, `CRC-16/X-25` (poly `0x8408`) LE `[124..125]`, `TX[119]=0xAA`. Clamp **`TX[1..96] <= 74` (`0x4A`)**, `TX[110]` in `1..4`. `TX[102] bit 0` = HardMute; `TX[103] bit 0` = Standby ACK (`poweroff` ONLY, held `>= 12 ms`). **`POWER` = `RX[5] bit 4 == 0`** (`>= 50 ms` debounce). **`DSX1128` Touch = `RX[0x2C..0x2F]`** BE 16-bit raw 10-bit `0..1023` (idle `~4,3`, `4`-sample `12 ms` debounce, `jumpMax=48`, affine `\|det\| >= 1e-6`). **NEVER select CS0.** |
| **Touch Strip (`AD7147`)** | `/dev/spidev2.0` (`ECSPI3` CS0, `DISP0_DAT0-3`, `SPI_MODE_3`, `1.5 MHz`, `32`-bit, `GPIO4_IO25` `cdc_pcon=1`, `GPIO4_IO28` INT) | **1 reg per CS frame:** write `(0xE000\|addr)<<16\|data`, read `0xE400\|addr`. Pos = `(0x7F - b[0]) & 0x7F`, contact = `(b[1]>>7)&1`. Strip LEDs `1..8` live in Panel TX mono `15..22`. |
| **Prophet-6 `DAC7811`** | `/dev/spidev4.0` (`ECSPI5` CS0, `SPI_MODE_1`, `1.5 MHz`, `16`-bit) | Clamp code **`[4..3276]`**, LUT `0x0085d450`, `>= 50 ms` IIR slew, **MSB-first `0x1000 \| code`** (`Load and update`). |
| **`GPIO_V2` Named Lines** | `/dev/gpiochip*` (`GPIO_V2_GET_LINE_IOCTL`) | `SEL_xDSF_THRU` (`GPIO5_IO05`, keep `0`), `LMT_xOFF_ON` (`GPIO5_IO06`, limiter), `MIDI_PASS` (`GPIO1_IO05`, reset `0` on exit). |

### 3.4 DIN MIDI, USB-A, USB-B & Ethernet (`LAN8720A-CP`)
- **DIN MIDI:** `serdev` on `UART2` (`31,250` baud, PIO `rx-trigger-level=1`), opened via ALSA RawMIDI card/port name.
- **USB-A Host (Front Stick):** `&usbotg` (`0x02184000`, `dr_mode="host"`, `IC502 TPS2557DRB` VBUS `GPIO4_IO15`, OC `GPIO4_IO14`), FAT32/exFAT + USB MIDI/Audio.
- **USB-B Device (Rear PC):** External Epson `S1R72V27` on 16-bit `WEIM` CS0 (`2b73:0015` `"PIONEER DJ TSP-16 MIDI"`). **NEVER export raw `/dev/mmcblk0`.**
- **Ethernet:** `eth0` (`fec` + `IC2602 LAN8720A-CP`, `PHYAD=1`, `100Base-TX` IPv4-only). Background DHCP (`udhcpc -n -t 3 -T 2`), else `sp16_ip=`, else `169.254.16.16/16`. Pro DJ Link `UDP 50000–50002` uses subnet broadcast + `IP_MULTICAST_IF=eth0`.

---

## 4. `BOOT-CONTRACT v0.2` (`sp16boot` + `sp16-app-init.sh` + `sp16-wdog`)

1. **Bundle Path:** `${BOOTMENU_STICK}/apps/sp16live/` with `app.ini` (`kernel=6.12`, `exe=launch.sh`, `data=sp16live`), self-contained Bookworm `armhf` `lib/ld-linux-armhf.so.3` + Mesa `etnaviv_dri.so` + `share/alsa/alsa.conf`.
2. **Environment Exports:** `BOOTMENU_UNIT=sp16`, `BOOTMENU_APP_ID=sp16live`, `BOOTMENU_APP_DIR`, `BOOTMENU_STICK`, `HOME`, `BOOTMENU_KERNEL=6.12`.
3. **Watchdog & Exit:** `sp16-wdog` owns `/dev/watchdog`; resets `k612.boots=0` after `GOOD_SEC=10 s`. App exits via `/run/sp16-next` (`menu` | `poweroff`) and `exit(0)`; `sp16-app-init.sh` remounts RO, calls `sp16-wdog --flush`, and resets via `1 s` WDOG1 timeout (`25–39 s` round-trip).

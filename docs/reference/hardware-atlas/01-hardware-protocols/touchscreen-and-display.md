# Touchscreen, Display, Backlight & Touch Strip Specification

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `EP085_Main_R` / `panelcom2_mcu` / kernel static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

This document specifies the complete display pipeline, dual framebuffer (`fb0` + `fb1`), Vivante `GC2000` GPU stack, backlight safety invariant (`INV-MS-BL`), **`DSX1128` 4-wire resistive touchscreen** over `M2 uCOM (IC8008)`, and **`IC7700 AD7147`** capacitive Touch Strip (`CDC ASSY`) on the Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`).

---

## 1. Display, Touch & Touch Strip Hardware Topology

```mermaid
flowchart TD
    subgraph LCD["DWX3867 LCD ASSY & Panel"]
        LVDS["IC7000 BU90R104 (LVDS0, NOT LVDS1)"]
        BUF["IC7300..IC7302 TC74LCX541FK (RGB666 Buffers)"]
        BIAS["IC7100 R1290K103A (V+18LCD, V+9R6LCD, V-6LCD)"]
        BL["IC7101 BD81A04EFV-M (PWM2_OUT -> pwm-backlight.1)"]
        CWX["CWX4352 800x480 16bpp TFT-LCD (@ 59.53 Hz)"]
        DSX["DSX1128 4-Wire Resistive Touch (YT/XR/YB/XL)"]
        LVDS --> BUF --> CWX
        BIAS --> CWX
        BL --> CWX
    end

    subgraph SOC["i.MX6Q SoC & Kernel (Linux 3.0.101)"]
        IPU["IPUv3 + /dev/fb0 (800x480) + /dev/fb1 (240x320)"]
        GPU["Vivante GC2000 galcore.ko (156 MHz, 16 MiB SZ_16M, IRQ 41/42/43)"]
        ECSPI1["ECSPI1 CS1 (/dev/subucom_spi0.1 128B @ 3ms)"]
        ECSPI3["ECSPI3 CS0 (/dev/cdc_spi2.0 4B @ 3ms)"]
    end

    subgraph FRONT["DWX3869 PADB ASSY & DWX3873 CDC ASSY"]
        M2["M2 uCOM IC8008 (pins 71/72/76/77/78 + Q8057/Q8061/Q8062)"]
        AD7147["IC7700 AD7147ACPZ500RL7 Touch Strip (GPIO4_IO25/28)"]
    end

    IPU -->|"LVDS0 (U1..U4, V1..V4)"| LVDS
    DSX -->|"Analog X/Y + P9_4 pen-down"| M2
    M2 -->|"RX[0x2C..0x2F]"| ECSPI1
    AD7147 --> ECSPI3
```

---

## 2. LCD Display, Dual Framebuffer (`/dev/fb0` + `/dev/fb1`), GPU & Backlight

### 2.1 Silicon & `QRT-ERR-02` (`LVDS0` vs `LVDS1`)

- **TFT Panel (`CWX4352`):** `800 × 480` WVGA `16 bpp` (`RGB565`), refreshed at **`59.53 Hz`** (`ipu1_pixel_clk_0 = 33 MHz`, `pll5_video_main_clk = 231 MHz`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.
- **LVDS Receiver (`IC7000 BU90R104`) & Buffers (`IC7300..IC7302 TC74LCX541FK`):** Driven from **`LVDS0`** (`U2/U1/U4/U3`, `V2/V1/V4/V3`), converting 4-pair LVDS to parallel RGB666 through three octal 3-state buffers (`CN7300` 60-pin FPC). *(`QRT-ERR-02`: `QRT1001 p.9` block diagram mislabels `LVDS1`, which is unused `[OBSERVED-SCHEMATIC]`.)*
- **LCD Bias (`IC7100 R1290K103A`):** Triple-output DC/DC generating `V+18LCD`, `V+9R6LCD`, and `V-6LCD` from `V+5R1D` (`Ton3` `165 ms`). *(Note `QRT-ERR-06`: `QRT1001 p.46` misprints `-6USB` for `V-6LCD` `[OBSERVED-SCHEMATIC]`.)*

### 2.2 Dual Framebuffer Configuration (`ERR-06`)

Live `sysfs` and `/dev/fb*` probing confirms **two active framebuffer devices** `[OBSERVED-HW-LIVE]`:
1. **`/dev/fb0` (`DISP3 BG`):** `800 × 480`, `16 bpp` (`RGB565`), `smem_len = 768,000 B` (virtual `800 × 960` when `FB_MULTI_BUFFER=2`), `59.53 Hz`, measured `mmap` write bandwidth **`272.58 MB/s`** `[OBSERVED-HW-LIVE]`.
2. **`/dev/fb1` (`DISP3 FG`):** `240 × 320` overlay plane (virtual `240 × 960`), `16 bpp`, stride `480`, `smem_len = 460,800 B` `[OBSERVED-HW-LIVE]`.

### 2.3 Backlight Driver (`IC7101 BD81A04EFV-M`) & `INV-MS-BL` Kernel Oops

- **Hardware Control:** `IC7101 BD81A04EFV-M` steps `V+5R1D_BL` to `V+10BL` via **`PWM2_OUT`** (`E19 LCD_PWM`, `pwm_clk_1 = 22 MHz`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.
- **Safe sysfs Node:** `/sys/class/backlight/pwm-backlight.1/brightness` (`248/248` observed live) `[OBSERVED-HW-LIVE]`.
- **`INV-MS-BL` Kernel Oops Warning:** Writing to `/sys/class/backlight/backlight/brightness` triggers an immediate **`Kernel Oops` (`do_DataAbort`)** null-pointer dereference inside `mutex_lock` $\rightarrow$ **`backlight_store_brightness+0x44/0xcc`** `[OBSERVED-HW-LIVE]`. Never write to `/sys/class/backlight/*` from userspace; control panel brightness via SPI `TX[110]` (`1..4`) and `TX[105..107]` (`DIM`) `[OBSERVED-HW-LIVE]`, `[DERIVED]`.

### 2.4 Vivante `GC2000` GPU (`galcore.ko`) & `-fb` / `-x11` Isolation

- **Live `galcore` Parameters:** Core clock **`156 MHz`**, contiguous memory pool **`16 MiB` (`16,777,216 B` / `SZ_16M`)**, IRQs **`41 / 42 / 43`** (`usageCount = 1` on stock `Xfbdev :0`, PID `1616`) `[OBSERVED-HW-LIVE]`.
- **Strict Stack Isolation:** Never mix `-fb` (`libGAL-fb.so`, `libEGL-fb.so`, `libGLESv2-fb.so.2.0.0`) and `-x11` (`libGAL-x11.so`, `libEGL-x11.so`, `libGLESv2-x11.so.2.0.0`) sonames in the same process. If loading dynamically via `dlopen(RTLD_NOW | RTLD_GLOBAL)`, load strictly in order: `libGAL.so` $\rightarrow$ `libEGL.so` $\rightarrow$ `libGLESv2.so` `[OBSERVED-FW-STATIC]`, `[DERIVED]`.
- **Viewport Restoration (`FBIOPAN_DISPLAY`):** Any direct `-fb` application using `FB_MULTI_BUFFER=2` must reset `xoffset = 0, yoffset = 0` via `FBIOPAN_DISPLAY` before exiting `[DERIVED]`.

```c
#include <linux/fb.h>
#include <sys/ioctl.h>

void sp16_fb_restore_clean(int fb_fd) {
    struct fb_var_screeninfo vinfo;
    if (ioctl(fb_fd, FBIOGET_VSCREENINFO, &vinfo) == 0) {
        vinfo.xoffset = 0;
        vinfo.yoffset = 0;
        ioctl(fb_fd, FBIOPAN_DISPLAY, &vinfo);
    }
}
```

---

## 3. `DSX1128` 4-Wire Resistive Touchscreen (`ERR-01`, NO I2C, NO `/dev/input/ts0`)

**Confirmed Hardware Reality (`ERR-01`):**
- There is **NO I2C touch controller** and **NO `/dev/input/ts0`** device node in Linux (`/dev/input` contains only `mice` and `uinput`; `tslib` variables in `/etc/rc.d/init.d/fslgnome` are unused legacy configuration) `[OBSERVED-HW-LIVE]`, `[OBSERVED-FW-STATIC]`.
- **`DSX1128`** (`DWX3867 LCD ASSY` `CN7502`) is a **4-wire resistive touch panel** (`YT`, `XR`, `YB`, `XL`) routed via `PADB_LCD` (`CN7500<->CN8012`) to **`M2 uCOM (IC8008)` pins `71/72/76/77/78`** (`AD_TPY_S`, `AD_TPX_S`, `SEL_V_TPY`, `SEL_V_TPX`, `Shunt`) and bias/shunt transistors **`Q8057`**, **`Q8061`**, **`Q8062`** on `DWX3869` `[OBSERVED-SCHEMATIC]`.
- In `panelcom2_mcu` (`FUN_0c097e`), `M2` controls `Q8057/61/62` via `P1_2..P1_4` (`PD1 = 0x1c`), senses pen-down on `P9_4`, alternates X/Y excitation (`AD0`/`AD1`), and packs `rawX`/`rawY` into SPI **`RX[0x2C..0x2F]`** on `/dev/subucom_spi0.1` (`3 ms` tick) `[OBSERVED-FW-STATIC]`.

### Raw Coordinates, 4-Sample Debounce (`12 ms`) & Factory Calibration

- **Idle / Release:** `(rawX, rawY) = (0, 0)` `[OBSERVED-FW-STATIC]`.
- **Active Range:** `rawX` in `45..967` (`50..959` clamped), `rawY` in `45..908` (`53..895` clamped) `[OBSERVED-FW-STATIC]`.
- **Debounce (`EP085_Main_R` `0x0055d7b4`):** `4`-bit shift register; touch activates on `0x0F` (**`4` frames = `12 ms`**) and releases on `0x00` `[OBSERVED-FW-STATIC]`.
- **Factory Affine Calibration (`/root/data/touchcalibration`):** `rawLeft = 940` (inverted X), `rawRight = 72`, `rawTop = 87`, `rawBottom = 866`, mapped onto a `720 × 405` span centered with offsets `+40, +29` on `800 × 480` `[OBSERVED-FW-STATIC]`:

```c
screen_x = 40 + ((940 - rawX) * 720) / (940 - 72);
screen_y = 29 + ((rawY - 87) * 405) / (866 - 87);
```

---

## 4. Capacitive Touch Strip (`IC7700 AD7147ACPZ500RL7`, `/dev/cdc_spi2.0`)

- **Hardware & Bus:** `IC7700 AD7147ACPZ500RL7` (`DWX3873 CDC ASSY`) communicates over **`ECSPI3 CS0`** (`/dev/cdc_spi2.0`, Major `152`, Minor `0`, `SPI_MODE_3`, `4` bytes @ `3 ms`), powered via `Q8043` (`GPIO4_IO25 iMX_CDC_Pcon` ball `P20`) with interrupt `GPIO4_IO28 iMX_CDC_xINT` (ball `R24`, `Obs Point 1`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`.
- **Live Telemetry (`Megasonda D4 cdc-probe`):** **`553,732` samples** read cleanly (`0` short reads), position range **`0..127`** `[OBSERVED-HW-LIVE]`.
- **Decoding (`b[0..3]`):** Position is `pos = (0x7f - b[0]) & 0x7f`; contact touch flag is bit `15` (`(b[1] >> 7) & 1`) `[OBSERVED-FW-STATIC]`.

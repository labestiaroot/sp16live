# PanelMicon SPI Protocol & Dual Sub-MCU Split (`/dev/subucom_spi0.1`)

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `EP085_Main_R` / `panelcom1_mcu` / `panelcom2_mcu` static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` `spi-probe` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

The front panel of the Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) is governed by two Renesas M16C/65 microcontrollers (`R5F364AENFA-U0` @ `16 MHz`) mounted on **`PADB ASSY (DWX3869)`** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`. Forensically decompiling both MCU binaries resolves the exact division of labor between **`M2 uCOM (IC8008)`** and **`M1 uCOM (IC8005)`** over `/dev/subucom_spi0.1` (`128 B @ 3 ms`).

---

## 1. Verified `M2 uCOM (IC8008)` vs `M1 uCOM (IC8005)` Functional Split

```mermaid
flowchart LR
    TOUCH["DSX1128 4-Wire Touch (YT/XR/YB/XL)"] -->|"P1_2..P1_4 (Q8057/61/62), P9_4, AD0/AD1"| M2["M2 uCOM IC8008 (SUB2 Rev.3671, 346 funcs)"]
    PADS["16 FSR Pads + 3 Pots (Drive/MVR/HPF)"] -->|"AD0..AD7 (RX[0x06..0x2b], RX[0x3f..0x5e])"| M2
    ENC["7 Rotary Encoders & Secondary Keys"] -->|"P1/P3/P4/P5/P8 (RX[2..5], RX[0x30..0x3d])"| M2
    M2 -->|"UART0 DMA0 (U0TB 0x025a -> 127 B)"| M1["M1 uCOM IC8005 (SUB1 Rev.5187, 479 funcs)"]
    M1 -->|"UART0 DMA1 (U0RB 0x025e: P1_7 & P7_5)"| M2
    M1 -->|"P0/P1/P4/P10 + P2_7/P3_1/P3_2 PWM"| LEDS["RGB Matrix TX[1..96], Mono, DIM, Brightness"]
    M1 -->|"P7_5 HardMute / P1_7 POWER / FAULT_DET"| PWR["Audio Mute + Standby + Power Supervisor"]
    M2 -->|"ECSPI1 CS1 128B @ 3ms + P8_2 XREADY2 + CRCD/CRCIN"| HOST["i.MX6Q /dev/subucom_spi0.1"]
```

| MCU | Silicon & Firmware | Functions (`Ghidra`) | Exact Hardware & Protocol Responsibilities |
| :--- | :--- | :---: | :--- |
| **`M2 uCOM (IC8008)`** | `R5F364AENFA-U0` (`16 MHz`), `PANELCOM2.mot` (`SUB2 Rev.3671`) | `346` | **SPI `128 B @ 3 ms` concentrator** (`ECSPI1 CS1` + hardware CRC-16/X-25 `CRCD/CRCIN` + **`P8_2 XREADY2`** pin `159`), **16-pad ADC scanner (`AD0..AD7`)** (`RX[0x06..0x25]` pressure & `RX[0x3f..0x5e]` contact), **3 potentiometers** (`0x26 DSF_DRIVE` `AD7`, `0x28 MAIN_VOLUME` `AD3`, `0x2a DSF_HP_CUTOFF` `AD5`), **4-wire resistive touch `DSX1128`** (`P1_2..P1_4` `Q8057/61/62`, `P9_4`, `AD0/AD1` $\rightarrow$ `RX[0x2c..0x2f]`), **7 rotary encoders** (`RX[0x30..0x3d]`), secondary buttons (`RX[2..5]`), and **`UART0` `DMA0`/`DMA1` bridge** forwarding `TX 0x02` (`127 B` payload) to `M1` `[OBSERVED-FW-STATIC]`. |
| **`M1 uCOM (IC8005)`** | `R5F364AENFA-U0` (`16 MHz`), `PANELCOM1.mot` (`SUB1 Rev.5187`) | `479` | **PWM driver for RGB LED matrix (`TX[1..96]`, scale `0..74`)** and **mono LEDs (`TX[97..101]`)** with **DIM (`TX[105..107]`)** and **Brightness (`TX[110]`)**; **`HardMute` actuator (`TX[102]` $\rightarrow$ `P7_5` LOW=mute, echoed back in `RX[62]` `DAT_0020be`)**; **physical `POWER/STANDBY` switch (`P1_7` active-LOW $\rightarrow$ `RX[5] bit 4`)**; **`Standby ACK` (`TX[103]`)**; `FAULT_DET` (`pin 26`) & `V+12SW_CONT` (`pin 23`) power supervisor; reset IC `IC8006 S-80927CNMC-G8X` (`pin 12`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`. |

---

## 2. Physical Bus, Kernel IOCTLs & Live `spi-probe` Telemetry

- **Linux Device Node:** `/dev/subucom_spi0.1` (Major `153`, Minor `1`; `ECSPI1`, `CS1`, `ecspi0_clk = 60 MHz`). *(`/dev/subucom_spi0.0` is strictly reserved for `iso_update` bootloader flashing of `PANELCOM1.mot` / `PANELCOM2.mot`)* `[OBSERVED-FW-STATIC]`.
- **Exchange Format:** Full-duplex **128 bytes** RX / TX every **`3 ms`**, **`BPW = 32`**, **`SPI_ENDIAN_BIG` (`endian = 1`)**, **CRC-16/X-25** (`0x8408` reflected) over bytes `0..123` `[OBSERVED-FW-STATIC]`.
- **Live Hardware Telemetry (`Megasonda D4 spi-probe`):** **`1,667` valid RX frames** (`1` CRC error), measured interval `min = 2290 us`, `avg = 2999.66 us`, `p95 = 3002 us`, `max = 3742 us`, with `TX[102]` $\leftrightarrow$ `RX[62]` echo correlation confirmed `[OBSERVED-HW-LIVE]`.

### 2.1 `struct subucom_ioc_transfer` & IOCTL Commands

```c
#include <stdint.h>

struct subucom_ioc_transfer {
    uint8_t  multi_id;   /* +0x00: 0 */
    uint8_t  _reserved;  /* +0x01: 0 */
    uint8_t  part_id;    /* +0x02: 0 */
    uint8_t  part_num;   /* +0x03: 1 */
    uint32_t bytes;      /* +0x04: 128 */
    uint64_t tx_buf;     /* +0x08: userspace pointer cast to uint64_t */
}; /* sizeof == 16 bytes */

#define SUBUCOM_IOC_MESSAGE_1   0x40107000UL
#define SUBUCOM_IOC_WR_TIMER_ST 0x40017001UL
#define SUBUCOM_IOC_WR_INTERVAL 0x40047002UL
#define SUBUCOM_IOC_WR_BPW      0x40027003UL
#define SUBUCOM_IOC_WR_RX_BYTES 0x40047004UL
#define SUBUCOM_IOC_WR_ENDIAN   0x40017009UL
```

### 2.2 Three Kernel Timer Traps (`subucom_spi.c`)

1. **Trap A — Persistent Global Timer (`-EBUSY`):** The `SCHED_FIFO 98` kernel timer persists across process exits. Always issue `SUBUCOM_IOC_WR_TIMER_ST = 0` **before** writing `BPW`, `ENDIAN`, `RX_BYTES`, or `INTERVAL` `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
2. **Trap B — Buffer Wipe on Timer Start (`H-03`):** Transitioning `WR_TIMER_ST` `0 -> 1` calls `subucom_spi_clear_buffers()`. Always enable **`WR_TIMER_ST = 1` before** queueing the first TX frame `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
3. **Trap C — `>= 8 ms` Flush Window (`INV-HW-06`):** After queuing a final TX frame (such as `Standby ACK`), sleep **`>= 8 ms`** (`>= 2` SPI ticks) before disabling `WR_TIMER_ST` or closing `fd` `[OBSERVED-HW-LIVE]`.

---

## 3. Inbound Frame Layout (`RX 0x01`, `M2 IC8008` $\rightarrow$ Host)

| Byte Range | Hex Offset | Type / Encoding | Verified Field & MCU Source |
| :--- | :--- | :--- | :--- |
| `0` | `0x00` | `uint8_t` | **Header:** Must equal **`0x01`** `[OBSERVED-FW-STATIC]`. |
| `1 .. 5` | `0x01 .. 0x05` | Bitfield | **Tactile Buttons (Active-LOW: `0 = pressed`):** `RX[1] bit 3` (`0x08`) = `HOME`; **`RX[5] bit 4` (`0x10`) = `POWER / STANDBY`** (from `M1 IC8005` **`P1_7`** via `UART0 DMA1` $\rightarrow$ `M2`) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`. |
| `6 .. 37` | `0x06 .. 0x25` | `16 × uint16_t` BE | **Pad Peak Pressure (`M2 AD0..AD7`):** 10-bit ADC peak (`hit >= 169`, `floor = 172`, `ceiling = 874`, `release = 84`) `[OBSERVED-FW-STATIC]`. |
| `38 .. 43` | `0x26 .. 0x2B` | `3 × uint16_t` BE | **3 Analog Pots (`M2` 10-bit ADC, `0..1023`):**<br/>• `0x26..0x27` = **`DSF_DRIVE`** (`AD7`, `1023 - raw`)<br/>• `0x28..0x29` = **`MAIN VOLUME`** (`AD3`, direct `raw`)<br/>• `0x2A..0x2B` = **`DSF_HP_CUTOFF`** (`AD5`, `1023 - raw`)<br/>*Apply deadband `>= 4 LSB` for resting ADC jitter* `[OBSERVED-FW-STATIC]`, `[DERIVED]`. |
| `44 .. 47` | `0x2C .. 0x2F` | `2 × uint16_t` BE | **`DSX1128` 4-Wire Resistive Touch (`M2 AD0/AD1`):** `rawX` (`0x2C..0x2D`, `45..967`), `rawY` (`0x2E..0x2F`, `45..908`); `(0,0)` on release `[OBSERVED-FW-STATIC]`. |
| `48 .. 61` | `0x30 .. 0x3D` | `7 × int16_t` BE | **7 Rotary Encoders (`M2`):** `48..59` = 6 parameter encoders (`PARA ASSY`), `60..61` = Browse selector (`S9321`) `[OBSERVED-FW-STATIC]`. |
| `62` | `0x3E` | `uint8_t` | **`UIHardMuteStatus` Echo (Bit 0):** Reflects **`M1` `P7_5` (`DAT_0020be`)**, mirroring `TX[102] & 1`. **NOT the Power button!** `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]` |
| `63 .. 94` | `0x3F .. 0x5E` | `16 × uint16_t` BE | **Pad Contact Word (`M2 AD0..AD7` min):** Fast pad touch word (`>= 60` = physical contact) `[OBSERVED-FW-STATIC]`. |
| `95 .. 123` | `0x5F .. 0x7B` | `uint8_t[]` | Diagnostic telemetry (covered by CRC) `[OBSERVED-FW-STATIC]`. |
| `124 .. 125`| `0x7C .. 0x7D` | `uint16_t` LE | **CRC-16/X-25** over bytes `0..123` `[OBSERVED-FW-STATIC]`. |
| `126 .. 127`| `0x7E .. 0x7F` | `uint8_t[2]` | Zero padding `[OBSERVED-FW-STATIC]`. |

---

## 4. Outbound Frame Layout (`TX 0x02`, Host $\rightarrow$ `M2` $\rightarrow$ `UART0 DMA0` $\rightarrow$ `M1 IC8005`)

| Byte Range | Hex Offset | Value / Range | Verified Field & `M1 IC8005` Action |
| :--- | :--- | :--- | :--- |
| `0` | `0x00` | `0x02` | **Header:** Mandatory TX identifier `[OBSERVED-FW-STATIC]`. |
| `1 .. 48` | `0x01 .. 0x30` | `16 × 3 B` (`0..74`) | **RGB LEDs `16..31` (Panel):** Unpacked by `M1` `FUN_0c51c2` (`0..74` / `0x4A` PWM scale; **never send `0..255`**) `[OBSERVED-FW-STATIC]`. |
| `49 .. 96` | `0x31 .. 0x60` | `16 × 3 B` (`0..74`) | **RGB LEDs `0..15` (Pads `1..16`):** Unpacked by `M1` `FUN_0c4fd4` (`0..74` PWM scale) `[OBSERVED-FW-STATIC]`. |
| `97 .. 101` | `0x61 .. 0x65` | Bitfield | **Monochrome LEDs:** Active-HIGH bits (`LEDs 11..14` Strip Modes, `30..33` Bar Lamps, `34` `TX[101] bit 1` = `OVER` DSF clip) `[OBSERVED-FW-STATIC]`. |
| `102` | `0x66` | `bit 0` | **`HardMute` Command:** `M1` `FUN_0c54e8` drives **`P7_5`** LOW (`1` = mute, fail-safe) or HIGH (`0` = unmute) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`. |
| `103` | `0x67` | `bit 0` | **`Standby ACK`:** `M1` `app_isr_vec42` latches `DAT_002093 = 1` to authorize 12V rail shutdown `[OBSERVED-FW-STATIC]`. |
| `104` | `0x68` | `bit 0` | **Controller Heartbeat:** `0` = host alive, `1` = detached `[OBSERVED-FW-STATIC]`. |
| `105 .. 107`| `0x69 .. 0x6B`| Bitmask | **DIM Control Flags:** `M1` `FUN_0c51c2` dims selected LEDs (not hardware blink registers) `[OBSERVED-FW-STATIC]`. |
| `110` | `0x6E` | `1 .. 4` | **Global Brightness:** `M1` `FUN_0c5664` sets PWM duty (`0x12 / 0x19 / 0x25 / 0x4b`; default `4`) `[OBSERVED-FW-STATIC]`. |
| `119` | `0x77` | `0xAA` | **Sync Marker:** Mandatory `0xAA` `[OBSERVED-FW-STATIC]`. |
| `124 .. 125`| `0x7C .. 0x7D`| `uint16_t` LE | **CRC-16/X-25** over `TX[0..123]` (checked by `M2` `CRCD/CRCIN` in `app_isr_vec12`) `[OBSERVED-FW-STATIC]`. |
| `126 .. 127`| `0x7E .. 0x7F`| `uint8_t[2]` | Zero padding `[OBSERVED-FW-STATIC]`. |

---

## 5. Reference Implementation: CRC-16/X-25 & SPI Exchange

```c
#include <fcntl.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

uint16_t sp16_crc16_x25(const uint8_t *buf, size_t len) {
    uint16_t crc = 0xFFFFu;
    for (size_t i = 0; i < len; ++i) {
        crc ^= (uint16_t)buf[i];
        for (int b = 0; b < 8; ++b) {
            crc = (crc & 1u) ? (uint16_t)((crc >> 1) ^ 0x8408u) : (uint16_t)(crc >> 1);
        }
    }
    return (uint16_t)(~crc & 0xFFFFu);
}

int sp16_subucom_open(void) {
    int fd = open("/dev/subucom_spi0.1", O_RDWR | O_CLOEXEC);
    if (fd < 0) return -1;

    uint8_t  timer_off = 0, endian = 1, timer_on = 1;
    uint16_t bpw = 32;
    uint32_t rx_bytes = 128, interval_ms = 3;

    /* Trap A: stop leftover global timer first */
    ioctl(fd, SUBUCOM_IOC_WR_TIMER_ST, &timer_off);
    ioctl(fd, SUBUCOM_IOC_WR_BPW,      &bpw);
    ioctl(fd, SUBUCOM_IOC_WR_ENDIAN,   &endian);
    ioctl(fd, SUBUCOM_IOC_WR_RX_BYTES, &rx_bytes);
    ioctl(fd, SUBUCOM_IOC_WR_INTERVAL, &interval_ms);

    /* Trap B: start timer before queuing TX frames */
    ioctl(fd, SUBUCOM_IOC_WR_TIMER_ST, &timer_on);
    return fd;
}

int sp16_subucom_send(int fd, const uint8_t leds_rgb[96], bool hard_mute, bool standby_ack) {
    uint8_t tx[128];
    memset(tx, 0, sizeof(tx));

    tx[0] = 0x02u;
    for (size_t i = 0; i < 96; ++i) {
        tx[1 + i] = (leds_rgb[i] > 74u) ? 74u : leds_rgb[i]; /* Clamp 0..74 */
    }
    tx[102] = hard_mute ? 1u : 0u;
    tx[103] = standby_ack ? 1u : 0u;
    tx[104] = 0u;
    tx[110] = 4u;
    tx[119] = 0xAAu;

    uint16_t crc = sp16_crc16_x25(tx, 124);
    tx[124] = (uint8_t)(crc & 0xFFu);
    tx[125] = (uint8_t)(crc >> 8);

    struct subucom_ioc_transfer xfer = {
        .multi_id = 0, ._reserved = 0, .part_id = 0, .part_num = 1,
        .bytes = 128, .tx_buf = (uint64_t)(uintptr_t)tx
    };
    return ioctl(fd, SUBUCOM_IOC_MESSAGE_1, &xfer);
}
```

# Power, PMIC (`PFUZE100`), `FAULT_DET` & Standby Sequencing Specification

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `EP085_Main_R` / `panelcom1_mcu` / `subucom_spi.c` static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

System power on the Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) is orchestrated across three layers: the **`IC202 MM3543BH` $\rightarrow$ `IC800 MMPF0100F0AEP` (`PFUZE100`)** PMIC power tree, the **`FAULT_DET`** hardware rail supervisor (`M1 uCOM IC8005`), and the bidirectional **`/dev/subucom_spi0.1`** Standby handshake `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`.

---

## 1. PMIC Power Tree (`IC202` $\rightarrow$ `IC800 PFUZE100`) & `23` Live Regulators

- **AC Adapter & Pre-Regulator:** External `12 V / 3 A` DC input (`DWR1553`) feeds always-on standby rails (`IC200 MM1856A50N` `V+5E`, `IC203 NJM2872BF33` `V+3R3E` for `M1 uCOM`). When `M1 uCOM (IC8005 pin 23)` asserts `V+12SW_CONT` (`Q209 RTQ040P02`), **`IC202 MM3543BH`** steps `V+12SW` down to **`V+4R2D`** feeding the main PMIC `[OBSERVED-SCHEMATIC]`.
- **Main PMIC (`IC800 MMPF0100F0AEP` `PFUZE100`):** Connected on `I2C2` (`U5/T7`, Linux **`i2c-1` address `0x08`**, driver `mc_pfuze`), interrupt **`GPIO7_IO13` (`gpio-205` `PMIC_xINT`, IRQ `461`)** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.

### Live Regulator Inventory (`/sys/class/regulator/regulator.0..22`, `Megasonda D4`)

| ID | Name | Voltage (`uV`) | Live State | ID | Name | Voltage (`uV`) | Live State |
| :--- | :--- | :---: | :---: | :--- | :--- | :---: | :---: |
| `regulator.0` | `dummy` | `unknown` | `unknown` | `regulator.12` | `PFUZE100_SW3B` | `1500000` | `enabled` |
| `regulator.1` | `vddpu` | `700000` | `disabled` | `regulator.13` | `PFUZE100_SW4` | `3150000` | `enabled` |
| `regulator.2` | `vddcore` | `1475000` | `enabled` | `regulator.14` | `PFUZE100_SWBST` | `5000000` | `enabled` |
| `regulator.3` | `vddsoc` | `1475000` | `enabled` | `regulator.15` | `PFUZE100_VSNVS` | `3000000` | `enabled` |
| `regulator.4` | `vdd2p5` | `2400000` | `enabled` | `regulator.16` | `PFUZE100_VREFDDR` | `750000` | `enabled` |
| `regulator.5` | `vdd1p1` | `1100000` | `enabled` | `regulator.17` | `PFUZE100_VGEN1` | `1500000` | `enabled` |
| `regulator.6` | `vdd3p0` | `3200000` | `enabled` | `regulator.18` | `PFUZE100_VGEN2` | `1500000` | `enabled` |
| `regulator.7` | `vmmc` | `3300000` | `enabled` | `regulator.19` | `PFUZE100_VGEN3` | `2500000` | `enabled` |
| `regulator.8` | `PFUZE100_SW1AB` | `1250000` | `enabled` | `regulator.20` | `PFUZE100_VGEN4` | `1800000` | `enabled` |
| `regulator.9` | `PFUZE100_SW1C` | `1250000` | `enabled` | `regulator.21` | `PFUZE100_VGEN5` | `3000000` | `enabled` |
| `regulator.10` | `PFUZE100_SW2` | `3300000` | `enabled` | `regulator.22` | `PFUZE100_VGEN6` | `3300000` | `enabled` |
| `regulator.11` | `PFUZE100_SW3A` | `1500000` | `enabled` | — | — | — | — |

---

## 2. `10` Analog Rails, `FAULT_DET` (`400 ms`) & Startup Sequence (`Ton0..Ton9`)

- **`10` Analog Audio Rails (`DWX3864` / `DWX3865`):** `V+12A` (`Q502`), `V-12A` (`IC501 NJW4155GM1-A`), `V+9OPA` (`IC5000`), `V-9OPA` (`IC5001`), `V+9ADDA` (`IC5002`), `V+9HP` (`IC5003`), `V-9HP` (`IC5004`), `V+5A` (`IC5005`), `V+3R3A` (`IC5006`), `V+5A_REF` (`IC5007`) `[OBSERVED-SCHEMATIC]`.
- **`FAULT_DET` (`8` Monitored Rails, `400 ms` Protection Shutdown):** `Q5000..Q5002` + `D5000/D5001/D5014` on `IO ASSY` monitor `5` analog rails (`V+OPA`, `V-OPA`, `V+5A`, `V+5A_REF`, `V+3R3A` $\rightarrow$ `A_FDET`), while `Q200..Q202` + `D200..D202` on `MAIN ASSY` monitor `3` digital rails (`V+5R1D`, `V+4R2D`, `V+3R3D`). Combined via `Q207` into `FAULT_DET` (`IC8005` pin `26`), any fault remaining LOW (`0 V`) for **`400 ms`** triggers `M1 uCOM` protection shutdown (`V+12SW_CONT` LOW) and flashes **`D9201` (`WAKE UP` LED)** red `[OBSERVED-SCHEMATIC]`.

```mermaid
flowchart LR
    PSU["V+12SW -> IC202 MM3543BH (V+4R2D)"] --> PMIC["IC800 MMPF0100F0AEP PFUZE100 (i2c-1 0x08, IRQ 461)"]
    PMIC -->|"Ton0 128ms..Ton8 8.2s"| SOC["i.MX6Q + CY2302 + LAN8720A + S2R72V27 + M2"]
    PMIC -->|"10 Analog Rails"| IO["DWX3865 IO ASSY (Codecs + Prophet-6)"]
    IO -->|"5 analog + 3 digital rails"| FAULT["FAULT_DET Supervisor (400 ms trip -> D9201 Red Blink)"]
    SOC -->|"Ton9 19.5s"| UNMUTE["xMUTE Released / TX[102]=0"]
```

### Deterministic Power-Up Sequence (`Ton0..Ton9`, `QRT1001 p.15`) `[OBSERVED-SCHEMATIC]`

| Stage | Timing | Trigger Reference | Key Rails / Resets Released |
| :--- | :---: | :--- | :--- |
| **`Pre-standby`** | `0 -> 280 ms` | `DC IN` (`V+3R3E`) | `M1_xRST` releases; `M1 uCOM` awaits `PWRSW_xON` |
| **`Ton0`** | `128 ms` | From `PWRSW_xON` | `V+12SW_CONT` $\rightarrow$ `V+4R2D` $\rightarrow$ `PMIC_ON_REQ` $\rightarrow$ `PFUZE100` core/DDR/IO rails + `24 MHz`/`32.768 kHz` |
| **`Ton1`** | `80 ms` | From `V+12SW_CONT` | `V+12A_CONT` $\rightarrow$ `V+12A`, `V+9A`, `V+9HP`, `V+9ADDA`, `V+5A`, `V+3R3A` |
| **`Ton2`** | `231 ms` | From `V+12SW_CONT` | `DDR_xRST`, `IMX_xRST`, `M2_xRST` release; `FAULT_DET` (`400 ms`) & `xAC_OFF` (`1 ms`) active |
| **`Ton3`** | `165 ms` | From `IMX_xRST` | `V+5R1D_CONT` $\rightarrow$ `V+5R1D`, `V+9R6LCD`, `V-6LCD`, `V+18LCD` |
| **`Ton4`** | `1.2 s` | From `IMX_xRST` | `LAN_xRST` releases (`IC2602 LAN8720A-CP`) |
| **`Ton5`** | `3.7 s` | From `IMX_xRST` | `CLK_CONT` (`IC3502` `22.5792 MHz`), `+92 ms` `ADDA_xRST`, `USBPWR_EN`, `eMMC_xRST` |
| **`Ton6 / Ton7`** | `4.8 s / +450 ms` | `IMX_xRST` / LCD | `LVDS0` signals start $\rightarrow$ `LCD_PWM` & `V+10BL` ramp up |
| **`Ton8`** | `8.2 s` | From `IMX_xRST` | `USBB_xRST` releases (`IC4100 S2R72V27`) |
| **`Ton9`** | **`19.5 s`** | From `IMX_xRST` | `xMUTE` rises & `LMUTE` drops (audio output unmuted) |

---

## 3. Power/Standby Button (`RX[5] bit 4`) & SPI Handshake Fixes

In custom userspace software, handling the Power/Standby switch (`KEY_STBY` on `DWX3876 STBY ASSY`) requires four strict hardware rules `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`:

1. **Read `RX[5] bit 4` (Active-LOW), NEVER `RX[62] & 1`:**
   - Physical `POWER/STANDBY` (`P1_7` on **`M1 uCOM IC8005`**, routed over `UART0 DMA1` to `M2` $\rightarrow$ SPI) is **`RX[5] bit 4`** (`((rx[5] >> 4) & 1u) == 0u` = pressed; `PowerManager::onButtonChanged` `0x005631b4`). Require `>= 17` consecutive frames (`~51 ms` at `3 ms` tick) debounce `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
   - `RX[62] & 1` is **NOT** the power button—it is the `UIHardMuteStatus` echo (`M1` `P7_5`, mirroring `TX[102]`) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
2. **Send `TX[102]=1`, `TX[103]=1`, `TX[119]=0xAA`:** `TX[102]=1` asserts `HardMute` (`P7_5` LOW) to prevent audio pops; `TX[103]=1` (`Standby ACK`) instructs `M1 uCOM` to drop `V+12SW_CONT` `[OBSERVED-FW-STATIC]`.
3. **Respect `subucom_spi.c` Timer Traps & `>= 8 ms` Flush Window:**
   - Stop leftover timer (`WR_TIMER_ST = 0`) before configuring `BPW`/`ENDIAN`/`INTERVAL` (Trap A).
   - Start timer (`WR_TIMER_ST = 1`) **before** queuing TX frames (Trap B, `clear_buffers`).
   - Sleep **`>= 8 ms`** (`nanosleep`) after queuing `TX[103]=1` before `WR_TIMER_ST = 0` / `close(fd)` (Trap C) `[OBSERVED-HW-LIVE]`.
4. **`H-05` Guard on Pin `93` (`GPIO3_IO29 POWER_OFF`):** Never call `read()` on `/dev/gpiodrv` pin `93` (`gpiodrv.c:151-178` flips direction to floating input and immediately kills power) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

---

## 4. Ordered Clean Shutdown Sequence & C Implementation

```mermaid
flowchart TD
    P1["1. Detect Power Button: ((rx[5] >> 4) & 1) == 0 for >= 51 ms (17 frames)"] --> P2
    P2["2. Assert HardMute: TX[102] = 1, TX[103] = 0"] --> P3
    P3["3. Stop Audio/UI & Sync: drain ALSA, sync(), unmount USB/ext4 overlays"] --> P4
    P4["4. Transmit Standby ACK: TX[102] = 1, TX[103] = 1, TX[119] = 0xAA + CRC-16/X-25"] --> P5
    P5["5. Mandatory Flush Window: nanosleep >= 8 ms (>= 2 SPI ticks), then WR_TIMER_ST=0 & close(fd)"]
```

```c
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>

#define SUBUCOM_IOC_MESSAGE_1   0x40107000UL
#define SUBUCOM_IOC_WR_TIMER_ST 0x40017001UL

/* Check POWER/STANDBY on RX[5] bit 4 (active-LOW, 51 ms debounce) */
bool sp16_check_power_button(const uint8_t rx[128], int *held_counter) {
    if (rx[0] != 0x01u) return false;
    bool is_pressed = (((rx[5] >> 4) & 1u) == 0u);
    if (!is_pressed) {
        *held_counter = 0;
        return false;
    }
    (*held_counter)++;
    return (*held_counter >= 17);
}

/* Execute ordered shutdown with >= 8 ms SPI flush window */
void sp16_execute_shutdown(int spi_fd, int (*send_tx_fn)(int, uint8_t, uint8_t)) {
    send_tx_fn(spi_fd, 1u, 0u); /* 1. HardMute first */
    sync();                     /* 2. Flush filesystems */
    send_tx_fn(spi_fd, 1u, 1u); /* 3. Standby ACK (TX[102]=1, TX[103]=1, TX[119]=0xAA) */

    struct timespec ts = { 0, 8000000L }; /* 4. >= 8 ms flush window */
    while (nanosleep(&ts, &ts) == -1 && errno == EINTR) {}

    uint8_t timer_off = 0;
    ioctl(spi_fd, SUBUCOM_IOC_WR_TIMER_ST, &timer_off);
    close(spi_fd);
}
```

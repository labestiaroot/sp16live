# Factory Test Mode, Firmware Update Mode, Service Specs & Reconciled Manual Errata

> **Epistemic Taxonomy (`ADR-022`):** Specifications in this document are `[OBSERVED-SCHEMATIC]` from Pioneer DJ Service Manual **`QRT1001`** (`72` pages), cross-validated against `[OBSERVED-HW-LIVE]` (`Megasonda` `D1..D8`) and `[OBSERVED-FW-STATIC]` (`v1.60` `Rev.6550`).

---

## 1. Factory Test Mode (`HOLD + TRACK + 16 STEP 1` — `PAGE 0..PAGE 12`)

`[OBSERVED-SCHEMATIC]` The TORAIZ SP-16 embeds a 13-screen factory diagnostic suite (`QRT1001 p.39–45`, `PDF p.42–48`):

- **Entry Combination:** Hold **`HOLD` + `TRACK` + `STEP 1` (pad/button 16 STEP 1)** simultaneously while powering ON until `PAGE 0 : VERSION` appears.
- **Navigation:** **`HOME`** advances to the next page; **`BACK`** returns to the previous page.
- **Exit:** Turn power OFF.
- **Numbering Note:** `QRT1001` indexes these 13 sequential modes as items `1..13`, whereas on-screen headers display **`PAGE 0`** through **`PAGE 12`**.

| # | On-Screen Header | Official Mode Name | `QRT1001` Ref (`PDF`) | Diagnostic Procedure & Hardware Verified |
| :---: | :--- | :--- | :--- | :--- |
| `1` | **`PAGE 0 : VERSION`** | Version Display Mode | p.39–40 (42–43) | Displays firmware revisions for `SYSTEM`, `MAIN APP`, `MAIN KERNEL`, `SUB1` (`M1 uCOM IC8005`), and `SUB2` (`M2 uCOM IC8008`). Uncalibrated pads blink red to signal missing `PAD` calibration. |
| `2` | **`PAGE 1 : LED TEST(1) - ALL ON`** | Mode for Making All LEDs Light On | p.39–40 (42–43) | Illuminates all matrix and direct panel LEDs (`ACTIVE`, `STBY`, `OVER`, `USB CONNECT`) and turns LCD `CWX4352` solid white. `STEP 1..4` buttons cycle the 16 pads and 16 step RGB LEDs through Red, Green, Blue, and White. |
| `3` | **`PAGE 2 : LED TEST(2) - ALL OFF`** | Mode for Making All LEDs Light Off | p.39, 41 (42, 44) | Extinguishes all panel LEDs and turns LCD solid black to check for stuck/dead LEDs and dark screen uniformity. |
| `4` | **`PAGE 3 : PAD CALIBRATION MODE`** | PAD Calibration Mode | p.39, 41 (42, 44) | Displays live raw ADC counts, stored calibration values (or `---`), and 3x calibration readings for `PAD1..PAD16` (`IC8008` pins `81..95, 97`). Hold GUI `RESET` >= 5 s to initialize; place official weighting jig **`GGF1685`** (`150 g ± 5 g`) on each pad and press hard button **`WAKE UP`** (3 s settle wait, 3x 1 s averaged acquisitions; valid range **`48..504`**), persisted to NAND `IC2601`. |
| `5` | **`PAGE 4 : BUTTON TEST`** | Mode for Confirmation of the Buttons | p.39, 42 (42, 45) | Verifies all tactile buttons individually (multi-button presses are invalid). Self-illuminating switches start lit and turn OFF when pressed; reports `LED-BUTTON(**/48) [OK]`, `MODE [OK]`, `SHIFT [OK]`, `RESULT(**/50) [OK]`. |
| `6` | **`PAGE 5 : AD TEST`** | Mode for Confirmation of the VRs (AD Value) | p.39, 42 (42, 45) | Displays live ADC values and prints `[OK]` once upper and lower voltage endpoints are reached: `MASTER` (`VR6800 AD_MVR`, `0–1023`), `DSF DRIVE` (`AD_DRIVE`, `0–1023`), `DSF HIGHPASS` (`AD_HPFCV`, `0–1023`), and `Y-PAD` Touch Strip (`IC7700 AD7147`, `0–127`). |
| `7` | **`PAGE 6 : ENCODER TEST`** | Mode for Confirmation of the Encoders | p.39, 43 (42, 46) | Displays quadrature step counts for `PUSH ENCODER` (`S9321 DSX1080` rotation + push switch `ON/OFF`) and `ENCODER (1)..(6)` (`PARA ASSY Enc_P1..P6_0/1`). |
| `8` | **`PAGE 7 : TOUCH PANEL TEST`** | Touch Panel Confirmation Mode | p.39, 43 (42, 46) | Verifies `DSX1128` 4-wire resistive touch accuracy using 4 corner target squares (turn blue -> `OK`) and live touch dots. Pressing **`REC`** launches 4-point red crosshair calibration (`UL`, `UR`, `LL`, `LR` + `REC`). |
| `9` | **`PAGE 8 : DEVICE TEST`** | Device Information Display Mode | p.39, 44 (42, 47) | Runs DIN-MIDI loopback (`MIDI OUT/THRU` -> `MIDI IN`, press `MIDI-CHECK` -> `OK`/`NG` across `UART2` + `IC3203 TLP2368`) and displays `MAC ADDRESS` (from NAND `IC2601`) and `IP ADDRESS` (`IC2602 LAN8720A-CP` `eth0`). |
| `10` | **`PAGE 9 : MASS STORAGE`** | Built-in Memory Quick Format | p.39, 44 (42, 47) | Exposes internal 8 GB eMMC (`IC3800 THGBMHG6C1LBAWL` on `uSDHC3`) over USB-B (`IC4100 S2R72V27` `JA4100`) when GUI `START` is held >= 5 s for backup or FAT quick format; press `END` after safe host ejection. |
| `11` | **`PAGE 10 : PRESET SAMPLE COPY`** | Built-in Memory Write Mode | p.39, 44 (42, 47) | Copies factory preset sound source samples from USB-A (`JA7600`, `IC502 TPS2557DRB`) into internal eMMC (`IC3800`) with 0..100% progress (`START COPY` -> `UNCONNECT`). |
| `12` | **`PAGE 11 : AUDIO TEST`** | Mode for Confirmation of the Audio Route | p.39, 45 (42, 48) | Routes `INPUT L/R` without fade-in/out via `OFF`, `MODE1`, `MODE2`, `MODE3`, and `LIMIT` (`green=ON`, `gray=OFF`): **`MODE1`** `INPUT -> OUT1-8 & PHONES` (`IC5203 -> IC5400 & IC6600`); **`MODE2`** `INPUT -> SND DAC (IC6000) / RTN ADC (IC6001) -> OUT7-8`; **`MODE3`** `INPUT -> Prophet-6 Analog Filter -> OUT1-2 & MASTER`; **`LIMIT`** toggles `LMT_CONT`/`LMT_xOFF` (`GPIO5_IO06`). |
| `13` | **`PAGE 12 : FACTORY RESET`** | Factory Reset | p.39, 45 (42, 48) | Resets utility preferences to factory shipment defaults while explicitly preserving **PAD calibration**, **Test-Mode touch calibration** (utility touch calibration is reset), and **Language** setting. |

---

## 2. Firmware Update Mode (`MODE + HOLD`)

`[OBSERVED-SCHEMATIC]` `[OBSERVED-FW-STATIC]` Standard field firmware updates use the built-in bootloader/updater sequence (`QRT1001 p.58`, `PDF p.61`):

```mermaid
flowchart LR
    PWRON["Power ON holding MODE + HOLD"] --> PROMPT["LCD: Connect USB storage device into top USB1"]
    PROMPT -->|"Insert FAT32 USB into JA7600 (wait ~10s)"| SIG["check_sig (Verify .UPD header, SHA/CRC32 & dm-crypt ISO)"]
    SIG --> VUP["version_up.sh -> iso_update"]
    VUP --> FLASH["Flash MAIN (mtd kernel/rootfs) + /dev/subucom_spi0.0 (SUB1/SUB2 .mot, ~2 min)"]
    FLASH --> DONE["Power OFF before removing USB stick"]
```

1. Hold **`MODE` + `HOLD`** while powering ON until LCD displays: `Connect USB storage device into top USB1`.
2. Insert a USB flash drive containing the `.UPD` package in the root directory into top USB-A port **`JA7600`** (`DWX3868 USBA ASSY`) and wait `~10 seconds`.
3. Update runs automatically (`~2 minutes` total). Screen progress messages report:
   - `MAIN system:* ->* apl:* ->* 38%`
   - `Ver.*.** -> Ver.*.**`
   - `SUB1 Rev* -> Rev * 38%` (`IC8005 M1 uCOM` via `/dev/subucom_spi0.0`)
   - `SUB2 Rev* -> Rev * 38%` (`IC8008 M2 uCOM` via `/dev/subucom_spi0.0`)
4. Turn OFF power before disconnecting the USB drive.

---

## 3. Service Specifications & Official Service Jigs (`QRT1001 p.5–6`)

`[OBSERVED-SCHEMATIC]` Electrical, mechanical, and tooling specifications from `QRT1001 p.5–6` (`PDF p.8–9`):

### 3.1 Electrical & Mechanical Specifications

| Domain | Parameter | Official Specification (`QRT1001 p.5`) |
| :--- | :--- | :--- |
| **AC Adapter (`DWR1553`)** | Input / Output / Standby | AC 100–240 V, 50/60 Hz, 0.9 A -> **DC 12 V, 3 A** (`0.5 W` standby) |
| **Main Unit** | Power / Weight / Dimensions | **DC 12 V, 2 A** · `3.2 kg` · `436.5 (W) x 74.3 (H) x 261.2 (D) mm` |
| **Environment** | Operating Temp / Humidity | `+5 °C to +35 °C` · `5% to 85% RH` (no condensation) |
| **Audio Digital** | Sample Rate / ADC / DAC | **`44.1 kHz`** · `24-bit` ADC (`IC5203`/`IC6001 AK5386VT`) · `32-bit` DAC (`IC5400 AK4458VN`, `IC6600`/`IC6000 AK4452`) |
| **Audio Performance** | Frequency / S/N / THD | `20 Hz to 20,000 Hz` · `112 dB` S/N · `0.002%` THD |
| **Audio Analog I/O** | `INPUT L/R` · `OUT1–8` · `PHONES` | Input max **`+16 dBu`** (`33 kOhm`); `OUT1–2/MASTER` & `OUT3–8` rated **`+16 dBu`** (`680 Ohm` out / `10 kOhm` load); `PHONES` `100 + 100 mW @ 32 Ohm` |

### 3.2 Official Service Jigs (`QRT1001 p.6, p.41`)

| Jig Part Number | Name | Exact Specification & Purpose |
| :--- | :--- | :--- |
| **`GGP1193`** | USB Cable | Standard PC USB connection cable (`USB-B` `JA4100`, `PAGE 9` Mass Storage & diagnostics). |
| **`GGF1685`** | PAD Calibration Weighting Jig | Calibrated reference mass: **`150 g ± 5 g`**, bottom diameter **`phi 10 mm` plain surface**, convex **`phi 12 mm`** (`PAGE 3 : PAD CALIBRATION MODE`). |

---

## 4. Power Architecture, `FAULT_DET`, Startup Sequence `Ton0..Ton9` & Test Points

### 4.1 Power Distribution, `FAULT_DET` (`8` Rails / `400 ms`), and `Ton0..Ton9` (`QRT1001 p.15, p.24`)

`[OBSERVED-SCHEMATIC]` `[OBSERVED-HW-LIVE]`
- **Standby Domain (`DWX3864`):** Always active when `DWR1553` (`V+12E`) is connected: `IC200 MM1856A50N` (`V+12E -> V+5E`) -> `IC203 NJM2872BF33` (`V+5E -> V+3R3E` for `IC8005 M1 uCOM` and Reset `IC8006 S-80927CNMC-G8X`).
- **Digital Pre-Regulator & PMIC (`DWX3864`):** `Q209 RTQ040P02` (`V+12SW_CONT` from `IC8005 pin 23`) feeds `IC202 MM3543BH` (`V+12SW -> V+4R2D`) -> `IC800 MMPF0100F0AEP` (`PFUZE100`, `i2c-1 0x08`, `GPIO7_IO13 PMIC_xINT` IRQ `461`, `23` live Linux regulators).
- **Analog Rails (`10` Rails, `DWX3864`/`DWX3865`):** `Q502 RTQ040P02` (`V+12A`), `IC501 NJW4155GM1-A` (`V-12A`), `IC5000..IC5004 NJM78M09/79M09DL1A` (`V+OPA`/`V-OPA`/`V+9A_ADDA`/`V+9HP`/`V-9HP`), `IC5005 UA78M05IKVURG3` (`V+5A`), `IC5006 UA78M33IKVUG3` (`V+3R3A`), `IC5007 NJM7805DL1A` (`V+5A_REF`).
- **`FAULT_DET` (`8` Monitored Rails, `400 ms` Window):** Digital fault transistors (`Q200..Q202` + `D200..D202`) on `DWX3864` combine with analog fault bus `A_FDET` (`Q5000..Q5002` + `D5000/D5001/D5014` via `CN5001/CN4 pin 13`) to drive `Q207 LTC024EEB` (`F_DET` pad -> `IC8005 pin 26`). When pulled `Low (0 V)` for `400 ms`, `IC8005` drops `V+12SW_CONT` (cutting `Q209`) and blinks **`D9201 WAKE UP LED` red** via `LED_STBY`.

| Monitored Rail | Polarity (`+` Over / `-` Under) | Detection Range | Center | Documented Fault Cause (`QRT1001 p.24`) |
| :--- | :---: | :---: | :---: | :--- |
| **`V+5R1D`** | `+` | `6.08 V to 7.17 V` | `6.61 V` | `IC201` IN/OUT short or short to another supply |
| **`V+5R1D`** | `-` | `3.97 V to 4.41 V` | `4.19 V` | Short to GND or another supply |
| **`V+4R2D`** | `+` | `4.88 V to 5.08 V` | `4.98 V` | `IC202` IN/OUT short or short to another supply |
| **`V+4R2D`** | `-` | `2.84 V to 3.51 V` | `3.17 V` | Short to GND or another supply |
| **`V+3R3D`** | `+` | `4.10 V to 4.26 V` | `4.18 V` | Short to another supply |
| **`V+3R3D`** | `-` | `2.31 V to 2.50 V` | `2.40 V` | Short to GND or another supply |
| **`V+OPA`** | `-` | `5.96 V to 7.03 V` | `6.48 V` | Short to GND or another supply |
| **`V-OPA`** | `-` | `-4.77 V to -7.17 V` | `-5.85 V` | Short to GND or another supply |
| **`V+5A`** | `+` | `6.25 V to 6.82 V` | `6.53 V` | `IC5005` IN/OUT short or short to another supply |
| **`V+5A_REF`** | `+` | `6.25 V to 6.82 V` | `6.53 V` | `IC5007` IN/OUT short or short to another supply |
| **`V+3R3A`** | `+` | `4.05 V to 5.23 V` | `4.62 V` | `IC5006` IN/OUT short or short to another supply |

#### Ordered Startup Sequence `Ton0..Ton9` (`QRT1001 p.15`, `PDF p.18`)

| Stage | Timing | Reference Edge | Sequence & Signals |
| :--- | :---: | :--- | :--- |
| **`Pre-standby`** | `0 -> 280 ms` | DC IN (`V+12E`, `V+5E`, `V+3R3E`) | 16 MHz clock starts; `M1_xRST` releases after `280 ms`; enters Standby awaiting `PWRSW_xON`. |
| **`Ton0`** | `128 ms` | From `PWRSW_xON` wake | `V+12SW_CONT` rises -> +4 ms `V+12SW` -> +10 ms `V-12A/V-9A/V-9HP`; +6.4 ms `V+4R2D` -> +3.2 ms `V+3VSNVS` -> +3.2 ms `PMIC_ON_REQ` -> core/DDR3/I/O rails & 24 MHz/32.768 kHz XTALs. |
| **`Ton1`** | `80 ms` | From `V+12SW_CONT` rising | `V+12A_CONT` rises -> +28 ms `V+12A`, `V+9A`, `V+9HP`, `V+9ADDA`, `V+5A`, `V+3R3A` rise. |
| **`Ton2`** | `231 ms` | From `V+12SW_CONT` rising | `DDR_xRST` releases 24 ms prior; `IMX_xRST` releases at `Ton2`, then `M2_xRST` releases and `FAULT_DET` (`400 ms`) / `xAC_OFF` (`1 ms`) monitoring begins. |
| **`Ton3`** | `165 ms` | From `IMX_xRST` rising | `V+5R1D_CONT` -> `V+5R1D` -> `V+9R6LCD` -> `V-6LCD` -> `V+18LCD`. |
| **`Ton4`** | `1.2 s` | From `IMX_xRST` rising | `LAN_xRST` releases (`IC2602 LAN8720A-CP`). |
| **`Ton5`** | `3.7 s` | From `IMX_xRST` rising | `CLK_CONT` enables 22.5792 MHz audio clock (+92 ms `ADDA_xRST` rises); `USBPWR_EN` enables `V+5R2USB`; `eMMC_xRST` pulses. |
| **`Ton6`** | `4.8 s` | From `IMX_xRST` rising | LCD `LVDS0` / RGB666 video signals start. |
| **`Ton7`** | `450 ms` | From LCD signals start | `LCD_PWM` rises & `V+10BL` ramps up (`Starting LCD display`). |
| **`Ton8`** | `8.2 s` | From `IMX_xRST` rising | `USBB_xRST` releases (`IC4100 S2R72V27`). |
| **`Ton9`** | `19.5 s` | From `IMX_xRST` rising | `xMUTE` rises & `L_MUTE` drops (`Mute canceled` / Normal State). |

### 4.2 Expected Voltages & Observation Points (`QRT1001 p.16–24`)

> Expected per-rail voltage tables in `QRT1001` refer to `[See 10.35 VOLTAGES]`, which resides in companion service manual **`QRT1002`**. Values below are directly observed in `QRT1001 p.16–24`.

| Point / Signal | Expected Value / Inspected Circuit | `QRT1001` Ref (`PDF`) |
| :--- | :--- | :--- |
| `V+3R3E` / `FAULT_DET` / `xRST` | `+3.3 V` standby / `Hi (+3.3 V)` normal, `Low (0 V)` abnormal / `Hi (+3.3 V)` released | p.16, 19, 24 (19, 22, 27) |
| `D5400` Anode / `L_MUTE (Obs 37)` | `~ +12 V` (`RY5400` coil) / `~ -12 V` (`L_MUTE`) | p.20, 22 (23, 25) |
| `Obs 1` / `Obs 4` | `CDC_INT` (`LOW` when touched) / `iMX_CDC_Pcon` | p.19 (22) |
| `Obs 7, 8, 9, 10, 20` | Inter-device SPI / I2C communication | p.16 (19) |
| `Obs 11, 12` / `Obs 13, 90` / `Obs 86–89` | `LVDS0` signal / `LCD_PWM` / RGB666 (`IC7300..IC7302 -> CWX4352`) | p.17 (20) |
| `Obs 15` / `Obs 26` / `Obs 28` | `MCK` from `IC2000` / `V+12SW_CONT` / `PWRSW_xON` | p.16, 22 (19, 25) |
| `Obs 56, 57, 59` / `Obs 62, 63` | `RMII` lines (`LAN8720A-CP`) / LAN differential pair | p.22 (25) |
| `Obs 66` / `Obs 68` / `Obs 69` | MIDI OUT / MIDI IN pre-optocoupler / MIDI IN post-`IC3203 TLP2368` | p.23 (26) |
| `Obs 67, 68, 70, 72` / `Obs 94, 95` | Encoder rotation signals / LED matrix `GRID` & `SEG` | p.17–18 (20–21) |
| `Obs 80–83` / `Obs 84` / `Obs 85` | `IC4100` EIM bus / `X4100` clock / USB-B `+D, -D` | p.22 (25) |
| `Obs A11, A12, A13` | `IC5203` pins 1–2 analog in, pin 9 I2S out / `IC5400` `ADAT_M` | p.20 (23) |
| `Obs A31, A32, A34, A37, A38, A39, A40, A41` | `IC6001` in/out, `LPF_FREQ_CV (+4.1..+4.8 V)`, `IC6203` LPF out, `IC6401` pin 1 (`~0 V`), `IC6402` HPF out, `IC6600` `ADAT_HP` & analog out | p.21 (24) |

---

## 5. All `10` Reconciled Service Manual Errata (`QRT-ERR-01..10`)

`[OBSERVED-SCHEMATIC]` `[OBSERVED-HW-LIVE]` Cross-checking `QRT1001` internal pin assignment tables against `QRT1001` block diagrams, flowcharts, and live hardware probes resolves **`10` manual errata**:

| Errata ID | `QRT1001` Location | Erroneous Claim in `QRT1001` / Prior Overlay | Reconciled Physical & Schematic Truth |
| :--- | :--- | :--- | :--- |
| **`QRT-ERR-01`** | `QRT1001 p.9` (`PDF p.12`) | Signal Block Diagram labels DIN MIDI on `IC2000` as **`UART3`**. | `QRT1001 p.31` pin table and live hardware prove DIN MIDI uses **`i.MX6Q UART2`** pins `R3` (`UART2_TX_DATA`) and `R5` (`UART2_RX_DATA`). |
| **`QRT-ERR-02`** | `QRT1001 p.9` (`PDF p.12`) | Signal Block Diagram labels LCD LVDS output on `IC2000` as **`LVDS1`**. | `QRT1001 p.32–33` pin table and live Linux kernel prove LCD uses **`LVDS0`** (`U2/U1/U4/U3/V2/V1/V4/V3`); `LVDS1` is unused. |
| **`QRT-ERR-03`** | `QRT1001 p.4` (`PDF p.7`) | *Notes on Replacing* lists `IC502` twice on `MAIN ASSY`: as `MM3543BH` and as `TPS2557DRB`. | `QRT1001 p.10` & `p.46` confirm `IC500`, `IC201`, `IC202` are `MM3543BH`, while **`IC502`** is **`TPS2557DRB`** (USB-A power switch). |
| **`QRT-ERR-04`** | `QRT1001 p.8` vs `p.4` | p.8 Wiring Diagram labels MIDI-IN as `JA3201` and OUT/THRU as `JA3200`; p.4 swaps them. | Both use identical `DKN1188` 5-pin DIN jacks; only `refDes` numbering differs between p.4 and p.8. |
| **`QRT-ERR-05`** | `QRT1001 p.23` (`PDF p.26`) | USB-A troubleshooting flowchart states `Failure in the USBA connector(JA4100)`. | `JA4100` (`DKN1237-A`) is USB-B on `MAIN ASSY`; the USB-A connector on `USBA ASSY` (`DWX3868`) is **`JA7600`** (`DKB1118-A`) per p.4 & p.8. |
| **`QRT-ERR-06`** | `QRT1001 p.46` (`PDF p.49`) | *About the Device* prints `IC7100` output as `V+18, 9.6, -6USB`, `IC5007` as `V+5REF`, and `IC6600` as `AK4452AN`. | `-6USB` is a typo for **`V-6LCD`** (p.10, p.15); `IC5007` rail is **`V+5A_REF`** (p.10, p.24); `IC6600` is printed as `AK4452VN` on p.4/10 and `AK4452AN` on p.46. |
| **`QRT-ERR-07`** | `QRT1001 p.11` (`PDF p.14`) | LED matrix table `M1_SEG46`/`M1_GRID0` prints `STEP4/12 BLUE` (duplicate of `M1_SEG43`) and `M1_GRID1` prints `STEP8/16 BLUE`. | Typo for `STEP7/15 BLUE` on `M1_SEG46`/`M1_GRID0` (matching `M1_SEG44/45` `STEP7/15 RED/GREEN`). |
| **`QRT-ERR-08`** | `QRT1001 p.14` (`PDF p.17`) | Encoder table lists both `Enc_P2_0` and `Enc_Sel_0` on `IC8008` `22pin`. | `QRT1001 p.27` `M2 uCOM` pin list confirms **pin `22`** is `Enc_Sel_0` (`P8_0`) and **pin `24`** is `Enc_P2_0` (`P7_6`). |
| **`QRT-ERR-09`** | `QRT1001 p.30` (`PDF p.33`) | `i.MX6Q AUD4_TXD` description states `8 SLOT TDM`. | Live `IC5400 AK4458VN` runs **`16ch S16_LE TDM256`** with 8 active even slots (`12/14` Main, `8/10`, `4/6`, `0/2`). |
| **`QRT-ERR-10`** | `QRT1001 p.7–9` vs legacy overlay | Legacy overlay had shifted names for `DWX3866..DWX3878` and printed `IC3203` as `TLP2366`. | Reconciled to official `QRT1001 p.7–9`: `DWX3866 MVR`, `DWX3868 USBA`, `DWX3870/71 SEQ1/2`, `DWX3872 BAR`, `DWX3873 CDC`, `DWX3874 PARA`, `DWX3875 DSF`, `DWX3876 STBY`, `DWX3878 MODE`; `IC3203` is **`TLP2368`**; added `RY5400` & `IC6401 NJMOP1772E`. |

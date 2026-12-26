# PCB Topology, Semiconductor BOM & Inter-Board Connectors Map

> **Epistemic Taxonomy (`ADR-022`):** Claims tagged `[OBSERVED-SCHEMATIC]` originate directly from Pioneer DJ Service Manual **`QRT1001`** (`72` pages: Cover + pp. 2–68, PDF pp. 4–71). Companion manual **`QRT1002`** (*Schematic Diagram, PCB Connection Diagram, PCB Parts List*, section `10.35 VOLTAGES`) is cross-referenced where `QRT1001` omits discrete passive part numbers. Claims tagged `[OBSERVED-HW-LIVE]` or `[OBSERVED-FW-STATIC]` reflect physical testbench and stock `v1.60` (`Rev.6550`) verification.

---

## 1. Complete 14-PCB Topology (`DWX3864..DWX3878`, Excluding Non-Existent `DWX3877`)

`[OBSERVED-SCHEMATIC]` The TORAIZ SP-16 chassis comprises **`14` printed circuit board assemblies** (`QRT1001 p.7–8`, `PDF p.10–11`). Assembly ID **`DWX3877` does not exist** in Pioneer DJ's official design numbering (it is omitted from Section 3.3 List of Assemblies, Section 4.1 Overall Wiring Diagram, and Section 9 Parts Lists).

| Assembly ID | Official Name (`QRT1001`) | Parent Group (`NSP`) | `QRT1001` Pages (`PDF`) | Electrical & Functional Role |
| :--- | :--- | :--- | :--- | :--- |
| **`DWX3864`** | **MAIN ASSY** | Standalone | p.4, 7–10, 46, 56, 67–68 (`PDF p.7, 10–13, 49, 59, 70–71`) | Core compute (`MCIMX6Q5EYM10AD`), 2x DDR3, 256 MiB SLC NAND, 8 GB eMMC, `PFUZE100` PMIC, `CY2302SXI-1` audio clock multiplier, `LAN8720A-CP` `100Base-TX` PHY, `S2R72V27` USB-B, `TPS2557DRB` USB-A power switch, DIN MIDI (`TLP2368` + `UART2` `R3/R5`), DC IN, POWER SW, digital fault monitor, hidden debug pads (`uSDHC2`, `JTAG`, `UART1`, `GPIO6_IO00/01`). |
| **`DWX3865`** | **IO ASSY** | `DWM2616 (AUDIO ASSY, NSP)` | p.4, 7–10, 24, 46, 55, 67–68 (`PDF p.7, 10–13, 27, 49, 58, 70–71`) | Audio I/O & Dave Smith Prophet-6 analog filter board: `AK4458VN` 8ch DAC, `AK4452VN/AN` HP & Send DACs, dual `AK5386VT` ADCs, `DAC7811IDGS` + `NJMOP1772E` HPF CV, dual `VSR1008` relays (`RY6200` + `RY5400`), LPF/HPF/Limiter op-amps, analog regulators (`IC5000..IC5007`), analog fault monitor (`A_FDET`), rear 1/4-in jacks (`INPUT L/R`, `OUT1-8`, `PHONES`), `INPUT LEVEL` pot (`VR5200`). |
| **`DWX3866`** | **MVR ASSY** | `DWM2616 (AUDIO ASSY, NSP)` | p.4, 7–8, 55, 67–68 (`PDF p.7, 10–11, 58, 70–71`) | Master Output Volume rotary potentiometer board (`VR6800 DCS1134`) carrying stereo `MasL/MasR IN/OUT` analog lines and `AD_MVR` wiper sense back to `IO ASSY` via BtoB `CN6800<->CN5600`. |
| **`DWX3867`** | **LCD ASSY** | Standalone | p.4, 7–10, 46, 51, 63–64 (`PDF p.7, 10–13, 49, 54, 66–67`) | Display & selector interface board: `BU90R104` LVDS receiver, `TC74LCX541FK` RGB666 buffers (`IC7300..IC7302`), `R1290K103A` LCD bias DC/DC (`V+18`, `V+9R6`, `V-6`), `BD81A04EFV-M` backlight driver (`V+10BL`), `S9321 DSX1080` rotary selector encoder, and bridges to `CWX4352` 800x480 TFT-LCD, `DSX1128` 4-wire touch panel, and `STBY ASSY`. |
| **`DWX3868`** | **USBA ASSY** | `DWM2616 (AUDIO ASSY, NSP)` | p.4, 7–9, 56, 67–68 (`PDF p.7, 10–12, 59, 70–71`) | Top-panel USB-A Host receptacle board (`JA7600 DKB1118-A`) carrying `5 V / 500 mA` `V+5R2D_USBA` and differential USB 2.0 `DP/DN` via BtoB `CN7601<->CN3501`. |
| **`DWX3869`** | **PADB ASSY** | `DWM2618 (PAD ASSY, NSP)` | p.7–10, 25–28, 46, 52–53, 65–66 (`PDF p.10–13, 28–31, 49, 55–56, 68–69`) | Front-panel controller & 16 performance pad pressure-sensitive FSR matrix board: hosts `M1 uCOM` (`IC8005 R5F364AENFA-U0`), Reset IC (`IC8006 S-80927CNMC-G8X`), `M2 uCOM` (`IC8008 R5F364AENFA-U0`), `DSX1128` resistive touch drive/shunt transistors (`Q8057/Q8061/Q8062`), CDC SPI buffers (`IC7701/IC8001/IC8002`, `Q8043`), and FFC hub. |
| **`DWX3870`** | **SEQ1 ASSY** | `DWM2618 (PAD ASSY, NSP)` | p.7–8, 54, 65–66 (`PDF p.10–11, 57, 68–69`) | Left step-sequencer & performance control sub-board (`STEP 1..8`, `TRACK`, `MUTE`, `SLICE`, `SCALE`, M1 RGB LEDs & M2 key matrix) via 21-pin FFC `CN7800<->CN8007` (shares identical PCB/circuitry with `SEQ2 ASSY`). |
| **`DWX3871`** | **SEQ2 ASSY** | `DWM2618 (PAD ASSY, NSP)` | p.7–8, 54, 65–66 (`PDF p.10–11, 57, 68–69`) | Right step-sequencer & transport control sub-board (`STEP 9..16`, `SHIFT`, `REC`, `STOP`, `PLAY`, `SCENE`, `PATTERN`, M1 RGB LEDs & M2 key matrix) via 21-pin FFC `CN9700<->CN8008` (shares identical PCB/circuitry with `SEQ1 ASSY`). |
| **`DWX3872`** | **BAR ASSY** | `DWM2618 (PAD ASSY, NSP)` | p.7–8, 54, 65–66 (`PDF p.10–11, 57, 68–69`) | 4-step Bar Selector / Bar Location buttons and LEDs (`M2_GRID0..3`, `M2_SEG8`, `M1_G0/G1_BAR`, `M1_S27/S28_BAR`) daisy-chained from `PARA ASSY` `CN9001<->CN8900`. |
| **`DWX3873`** | **CDC ASSY** | `DWM2618 (PAD ASSY, NSP)` | p.4, 7–10, 46, 53, 65–66 (`PDF p.7, 10–13, 49, 56, 68–69`) | Capacitive Touch Strip board hosting `IC7700` (`AD7147ACPZ500RL7` Capacitance-to-Digital Converter) on `ECSPI3` via 9-pin FFC `CN7700<->CN8003`. |
| **`DWX3874`** | **PARA ASSY** | `DWM2619 (SUB ASSY, NSP)` | p.7–8, 52, 63–64 (`PDF p.10–11, 55, 66–67`) | 6-encoder parameter strip (`Enc_P1..P6_0/1`), transport/bar LEDs & switches, and bridge to `BAR ASSY` via `CN9000<->CN8006` (30p) and `CN9001<->CN8900` (12p). |
| **`DWX3875`** | **DSF ASSY** | `DWM2619 (SUB ASSY, NSP)` | p.7–8, 21, 54, 65–66 (`PDF p.10–11, 24, 57, 68–69`) | Dave Smith Analog Filter front-panel control board: `DRIVE` pot (`AD_DRIVE`), `LOW PASS CUTOFF` & `RESONANCE` analog pots (`LPF_FREQ_CV` via `IC6900`, `LPF_RES_BOOST_CV`), `HIGH PASS CUTOFF` pot (`AD_HPFCV`), `OVER` LED (`LED_CLIP`), `ACTIVE` button & LED (`KEY_ACTIVE`, `LED_ACTIVE`). |
| **`DWX3876`** | **STBY ASSY** | `DWM2619 (SUB ASSY, NSP)` | p.7–8, 24, 55, 63–64 (`PDF p.10–11, 27, 58, 66–67`) | Top-right `USB STOP / WAKE UP` tactile switch (`KEY_STBY`) and dual-purpose status/fault LED (`D9201` driven by `LED_STBY`; blinks red on `FAULT_DET` power abnormality). |
| **`DWX3878`** | **MODE ASSY** | `DWM2618 (PAD ASSY, NSP)` | p.7–8, 53, 65–66 (`PDF p.10–11, 56, 68–69`) | Left Touch Strip mode-select LED/button board (`PITCH`, `REPEAT`, `USER1`, `USER2`, `HOLD`; `M1_GRID0..2_MODE`, `M1_SEG1_MODE`, `M1_SEG6`) via 6-pin FFC `CN9400<->CN8013`. |

```mermaid
flowchart TD
    MAIN["DWX3864 MAIN ASSY (IC2000 i.MX6Q + IC800 PFUZE100)"]
    IO["DWX3865 IO ASSY (AKM Codecs + Prophet-6 Filter)"]
    MVR["DWX3866 MVR ASSY (VR6800 Main Out)"]
    USBA["DWX3868 USBA ASSY (JA7600 USB-A)"]
    LCD["DWX3867 LCD ASSY (BU90R104 + R1290K103A + BD81A04EFV-M)"]
    TFT["CWX4352 800x480 TFT-LCD + DSX1128 4-Wire Touch"]
    STBY["DWX3876 STBY ASSY (WAKE UP Switch + D9201 LED)"]
    PADB["DWX3869 PADB ASSY (M1 IC8005 + M2 IC8008 + 16 FSR Pads)"]
    MODE["DWX3878 MODE ASSY (HOLD / MODE / Touch Strip Modes)"]
    CDC["DWX3873 CDC ASSY (IC7700 AD7147 Touch Strip)"]
    SEQ1["DWX3870 SEQ1 ASSY (STEP 1-8 + TRACK..SCALE)"]
    SEQ2["DWX3871 SEQ2 ASSY (STEP 9-16 + Transport)"]
    PARA["DWX3874 PARA ASSY (6 Encoders + Transport LEDs)"]
    BAR["DWX3872 BAR ASSY (Bar Location / Selector 1-4)"]
    DSF["DWX3875 DSF ASSY (Drive / Cutoff / Res / HPF Pots)"]

    MAIN -->|"CN3/CN5000 21p Audio & CN4/CN5001 21p Ctrl+Pwr"| IO
    MAIN -->|"CN3501/CN7601 11p USB-A"| USBA
    MAIN -->|"CN2/CN7000 30p DDD1754-A (LVDS0 + PWM)"| LCD
    MAIN -->|"CN1/CN8011 32p DDD1753-A (SPI + IRQ + PwrCtrl)"| PADB
    IO -->|"CN5600/CN6800 11p BtoB"| MVR
    IO -->|"CN5601/CN8002 4p DDD1763-A (AD_MVR)"| PADB
    IO -->|"CN5002/CN6901 8p DDD1765-A (LPF CV + Rails)"| DSF
    LCD -->|"CN7300 60p + CN7502 4p + CN7100 2p"| TFT
    LCD -->|"CN7501/CN9200 4p DDD1756-A"| STBY
    PADB -->|"CN8012/CN7500 23p DDD1755-A (Touch + EncSel + STBY)"| LCD
    PADB -->|"CN8005/CN6900 10p DDD1533-A (AD_DRIVE/HPFCV)"| DSF
    PADB -->|"CN8013/CN9400 6p DDD1762-A"| MODE
    PADB -->|"CN8003/CN7700 9p DDD1761-A (ECSPI3)"| CDC
    PADB -->|"CN8007/CN7800 21p DDD1759-A"| SEQ1
    PADB -->|"CN8008/CN9700 21p DDD1760-A"| SEQ2
    PADB -->|"CN8006/CN9000 30p DDD1757-A"| PARA
    PARA -->|"CN9001/CN8900 12p DDD1758-A"| BAR
```

---

## 2. Complete Semiconductor, Relay & Optocoupler BOM (`97` Components Grouped by PCB)

`[OBSERVED-SCHEMATIC]` Every entry below matches `QRT1001` (`97` total components: `28` on `DWX3864`, `50` on `DWX3865`, `6` on `DWX3867`, `10` on `DWX3869`, `1` on `DWX3873`, `1` on `DWX3875`, `1` on `DWX3876`). Where `QRT1001` omits a discrete part number and defers to `QRT1002`, it is explicitly labeled `UNSPECIFIED_*`.

### 2.1 `DWX3864` — `MAIN ASSY` (`28` Components)

| RefDes | Part Number | Manufacturer | `QRT1001` Ref (`PDF`) | Function & Bus / Pins |
| :--- | :--- | :--- | :--- | :--- |
| **`IC200`** | `MM1856A50N` | Mitsumi | p.9, 10, 24, 46 (12, 13, 27, 49) | LDO regulator `V+12E` -> `V+5E` (always on at DC IN) |
| **`IC201`** | `MM3543BH` | Mitsumi | p.4, 9, 10, 24, 46 (7, 12, 13, 27, 49) | DC/DC converter `V+12SW` -> `V+5R1D` (controlled by `V+5R1D_CONT`) |
| **`IC202`** | `MM3543BH` | Mitsumi | p.4, 9, 10, 24, 46 (7, 12, 13, 27, 49) | DC/DC pre-regulator `V+12SW` -> `V+4R2D` feeding PMIC `IC800` |
| **`IC203`** | `NJM2872BF33` | NJR | p.9, 10, 24, 46 (12, 13, 27, 49) | LDO regulator `V+5E` -> `V+3R3E` (standby 3.3V domain for `M1 uCOM` & Reset IC) |
| **`IC500`** | `MM3543BH` | Mitsumi | p.9, 10, 23, 46 (12, 13, 26, 49) | DC/DC converter `V+12SW` -> `V+5R2D_USB` for USB-A bus power (`IC502`) |
| **`IC501`** | `NJW4155GM1-A` | NJR | p.4, 9, 10, 46 (7, 12, 13, 49) | Inverting DC/DC converter `V+12SW` -> `V-12A` |
| **`IC502`** | `TPS2557DRB` | Texas Instruments | p.4, 9, 10, 23, 46 (7, 12, 13, 26, 49) | USB-A Host current-limited power switch (`5 V / <=500 mA`, `USBPWR_EN V5`, `USBPWR_OC T6 GPIO4_IO14`) |
| **`IC800`** | `MMPF0100F0AEP` | Freescale/NXP | p.4, 9, 10, 22, 46 (7, 12, 13, 25, 49) | `PFUZE100` PMIC from `V+4R2D`: `I2C2 (U5/T7)` (`i2c-1 0x08`), `PMIC_ON_REQ (D11)`, `PMIC_xINT (P6 GPIO7_IO13)` IRQ `461`, `23` live regulators |
| **`IC2000`** | `MCIMX6Q5EYM10AD` | NXP/Freescale | p.4, 9, 10, 29–38, 46 (7, 12, 13, 32–41, 49) | MAIN uCOM (`i.MX6Quad` SoC @ `996 MHz`): MMDC DDR3, GPMI NAND, uSDHC3 eMMC, uSDHC2 debug, EIM 16-bit, ENET RMII, USB_OTG, LVDS0, AUD4/5/6, I2C1/2, ECSPI1/3/5, UART1/2, PWM2, JTAG |
| **`IC2300`** | `K4B4G1646D-BCMA` | Samsung | p.4, 9, 10, 46 (7, 12, 13, 49) | 4Gbit (x16) DDR3 SDRAM (`MMDC DRAM_DATA00..15`, `ADDR00..14`, `V+1R5DDR`, `V+0R75MVREF`) |
| **`IC2301`** | `K4B4G1646D-BCMA` | Samsung | p.4, 9, 10, 46 (7, 12, 13, 49) | 4Gbit (x16) DDR3 SDRAM (`MMDC DRAM_DATA16..31`, paired with `IC2300` for 32-bit 1 GiB @ 528 MHz) |
| **`IC2601`** | `MX30LF2G18AC-TI` | Macronix | p.4, 9, 10, 23, 46 (7, 12, 13, 26, 49) | 256 MiB SLC GPMI-NAND Flash (`mtd0..mtd15`, 8-bit `NANDF_D0..7`) |
| **`IC2602`** | `LAN8720A-CP` | SMSC/Microchip | p.9, 10, 22, 46 (12, 13, 25, 49) | **`100Base-TX` RMII Fast Ethernet PHY ONLY** (`PHYAD=1`, `ENET_MDC V20`, `MDIO V23`, `ENET_ETHER_INT C19 GPIO2_IO13`, `ENET_xRST B20 GPIO2_IO14`) |
| **`IC3201`** | `UNSPECIFIED_THRU_GATE` | Unknown (Logic) | p.9, 23 (12, 26) | DIN MIDI OUT/THRU multiplexer/gate controlled by `MIDI_PASS` (`R4 GPIO1_IO05`) |
| **`IC3203`** | `TLP2368` | Toshiba | p.9, 23 (12, 26) | High-speed photocoupler isolating DIN MIDI IN (`MIDI_RXD` -> `i.MX6Q UART2_RX_DATA` pin `R5`; labeled `UART3` in p.9 diagram) |
| **`IC3500`** | `NJM2831F33` | NJR | p.9, 10, 46 (12, 13, 49) | LDO regulator `V+12SW` -> `V+3R3D_CLK` for audio clock domain (gated by `CLK_CONT R1 GPIO7_IO12`) |
| **`IC3502`** | `CY2302SXI-1` | Cypress | p.9, 10, 46 (12, 13, 49) | Audio clock multiplier (`22.5792 MHz -> 45.1584 MHz / MCK`, `CLK1_P D7`, `V+3R3D_CLK`) |
| **`IC3800`** | `THGBMHG6C1LBAWL` | Toshiba | p.4, 9, 10, 23, 46 (7, 12, 13, 26, 49) | 8 GB eMMC Flash (`uSDHC3` 8-bit `CMD`, `CLK`, `DATA0..7`, `eMMC_xRST D15`, `7.3 GiB` `/mnt/emmc`) |
| **`IC4100`** | `S2R72V27` | Epson | p.9, 10, 22, 46 (12, 13, 25, 49) | USB 2.0 Hi-Speed Device controller for USB-B (`JA4100`), 16-bit EIM bus (`EIM_D0..15`, IRQ `381` `EIM_xINT R22`, `EIM_xDREQ R21`, `USBB_xRST N19`, `X4100`) |
| **`Q200`** | `LSAR523UB` | ROHM | p.24 (27) | PNP monitoring transistor for `V+5R1D` overpower vs `V+3R3D` (`FAULT_DET` wired-OR) |
| **`Q201`** | `LSAR523UB` | ROHM | p.24 (27) | PNP monitoring transistor for `V+4R2D` overpower / `V+5R1D` undervoltage (`FAULT_DET` wired-OR) |
| **`Q202`** | `LSAR523UB` | ROHM | p.24 (27) | PNP monitoring transistor for `V+3R3D` overpower / `V+4R2D` undervoltage (`FAULT_DET` wired-OR) |
| **`Q207`** | `LTC024EEB` | ROHM | p.24 (27) | Digital NPN output transistor driving `FAULT_DET` (`Low=Abnormal`, `Hi=Normal`, pad `F_DET` -> `IC8005 pin 26`) |
| **`Q209`** | `RTQ040P02` | ROHM | p.9, 10, 24 (12, 13, 27) | P-ch MOSFET main power switch (`V+12E` -> `V+12SW`, controlled by `V+12SW_CONT` `IC8005 pin 23`) |
| **`Q502`** | `RTQ040P02` | ROHM | p.9, 10 (12, 13) | P-ch MOSFET analog rail power switch (`V+12SW` -> `V+12A`, controlled by `V+12A_CONT` `IC8005 pin 22`) |
| **`D200`** | `DA2J101` | Panasonic | p.24 (27) | Wired-OR fault detection diode on `Q200` collector -> `Q207` base |
| **`D201`** | `DA2J101` | Panasonic | p.24 (27) | Wired-OR fault detection diode on `Q201` collector -> `Q207` base |
| **`D202`** | `DA2J101` | Panasonic | p.24 (27) | Wired-OR fault detection diode on `Q202` collector -> `Q207` base |

### 2.2 `DWX3865` — `IO ASSY` (`50` Components)

| RefDes | Part Number | Manufacturer | `QRT1001` Ref (`PDF`) | Function & Bus / Pins |
| :--- | :--- | :--- | :--- | :--- |
| **`IC5000`** | `NJM78M09DL1A` | NJR | p.9, 10, 46 (12, 13, 49) | +9V linear regulator for `V+OPA` (from `V+12A`) |
| **`IC5001`** | `NJM79M09DL1A` | NJR | p.9, 10, 46 (12, 13, 49) | -9V linear regulator for `V-OPA` (from `V-12A`) |
| **`IC5002`** | `NJM78M09DL1A` | NJR | p.9, 10, 46 (12, 13, 49) | +9V linear regulator for `V+9A_ADDA` (from `V+12A`) |
| **`IC5003`** | `NJM78M09DL1A` | NJR | p.9, 10, 46 (12, 13, 49) | +9V linear regulator for `V+9HP` (from `V+12A`) |
| **`IC5004`** | `NJM79M09DL1A` | NJR | p.9, 10, 46 (12, 13, 49) | -9V linear regulator for `V-9HP` (from `V-12A`) |
| **`IC5005`** | `UA78M05IKVURG3` | Texas Instruments | p.9, 10, 24, 46 (12, 13, 27, 49) | +5V linear regulator for `V+5A` (from `V+9A_ADDA`) |
| **`IC5006`** | `UA78M33IKVUG3` | Texas Instruments | p.9, 10, 24, 46 (12, 13, 27, 49) | +3.3V linear regulator for `V+3R3A` (from `V+9A_ADDA`) |
| **`IC5007`** | `NJM7805DL1A` | NJR | p.9, 10, 24, 46 (12, 13, 27, 49) | +5V reference regulator for `V+5A_REF` / `V+5REF` (from `V+9A_ADDA`) |
| **`IC5008`** | `UNSPECIFIED_CLK_BUF` | Unknown (Logic) | p.20 (23) | Audio clock buffer (pin 4 output drives MCK/BCK to `IC5203` & `IC5400`) |
| **`IC5009`** | `UNSPECIFIED_CLK_BUF` | Unknown (Logic) | p.21 (24) | Audio clock buffer (pin 4 output drives MCK/BCK to `IC6001` & `IC6600`) |
| **`IC5012`** | `UNSPECIFIED_CLK_BUF` | Unknown (Logic) | p.20 (23) | Audio clock buffer (pin 4 output to `IC5203`) |
| **`IC5016`** | `UNSPECIFIED_CLK_BUF` | Unknown (Logic) | p.21 (24) | Audio clock buffer (pin 4 output to `IC6001`/`IC6600`) |
| **`IC5200`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: `INPUT L/R` pre-amp stage 1 before `VR5200 INPUT LEVEL` |
| **`IC5201`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: `INPUT` stage 2 after `VR5200` -> `IC5202` |
| **`IC5202`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: `INPUT` stage 3 / limiter interface (receives `LMT_CONT`) -> `IC5203` pins 1, 2 |
| **`IC5203`** | **`AK5386VT`** | AKM | p.9, 10, 20, 46 (12, 13, 23, 49) | 2-channel 24-bit Input ADC (`+16 dBu` max, `33 kOhm`, pin 9 I2S out -> `AUD5_RXD` `ADAT_INPUT`; misnamed `AK5358` in GPL kernel source `ERR-02`) |
| **`IC5400`** | `AK4458VN` | AKM | p.4, 9, 10, 20, 46 (7, 12, 13, 23, 49) | 8-channel 32-bit Multi-Out DAC (`OUT1..8`, `AUD4_TXD` `16ch S16_LE TDM256`, `I2C0 0-0010`, `ADDA_xRST`) |
| **`IC5401`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: `OUT3-4` DAC differential-to-single-ended buffer -> `IC5602` |
| **`IC5402`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: `OUT5-6` DAC differential-to-single-ended buffer -> `IC5603` |
| **`IC5403`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: `OUT1-2/MASTER` DAC LPF/buffer (feeds `IC5404` and `RY6200` Master-send tap) |
| **`IC5404`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: `OUT1-2/MASTER` dry path buffer feeding `RY5400` |
| **`IC5405`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: `OUT7-8` DAC differential-to-single-ended buffer -> `IC5604` |
| **`IC5600`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: Post-`RY5400` driver feeding `MAIN OUT` pot `VR6800` (`CN5600/CN6800`) |
| **`IC5601`** | `NJM4580MD` | NJR | p.9, 20 (12, 23) | Dual op-amp: Post-`MAIN OUT` output driver before `MUTE` -> `JA5600/JA5601` |
| **`IC5602`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: `OUT3-4` output stage before `MUTE` -> `JA5602/JA5603` |
| **`IC5603`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: `OUT5-6` output stage before `MUTE` -> `JA5604/JA5605` |
| **`IC5604`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: `OUT7-8` output stage before `MUTE` -> `JA5606/JA5607` |
| **`IC6000`** | `AK4452VN` | AKM | p.4, 9, 10, 45, 46 (7, 12, 13, 48, 49) | 2-channel DSF Send DAC (`AUD6_TXD` `ADAT_DSF_SND` I2S, `I2C0 0-0013`, `ADDA_xRST`) |
| **`IC6001`** | **`AK5386VT`** | AKM | p.9, 10, 21, 45, 46 (12, 13, 24, 48, 49) | 2-channel DSF Return ADC (pins 1, 2 analog return via `ATT`, pin 9 I2S out -> `AUD6_RXD` `ADAT_DSF_RTN`; misnamed `AK5358` in GPL kernel source `ERR-02`) |
| **`IC6002`** | `NJM4580MD` | NJR | p.9 (12) | Dual op-amp: DSF Send DAC buffer feeding `RY6200` |
| **`IC6203`** | `UNSPECIFIED_OPAMP_LPF` | Unknown (Dual Op-Amp) | p.21 (24) | Prophet-6 LPF stage op-amp (pins 1, 7 audio output `Obs A37` -> HPF stage) |
| **`IC6400`** | `DAC7811IDGS` | Texas Instruments | p.9, 21, 46 (12, 24, 49) | 12-bit multiplying current-output DAC for Prophet-6 HPF CV (`ECSPI5` `D20/B21/C20`) |
| **`IC6401`** | `NJMOP1772E` | NJR | p.9, 21 (12, 24) | Precision op-amp I-to-V converter / buffer for `IC6400 DAC7811IDGS` -> `HPF_FREQ_CV` (pin 1 `~0 V` virtual ground, `Obs A38`) |
| **`IC6402`** | `UNSPECIFIED_OPAMP_HPF` | Unknown (Dual Op-Amp) | p.21 (24) | Prophet-6 HPF stage output op-amp (pins 1, 7 `Obs A39` -> `ATT` -> `IC6001` & `RY5400`) |
| **`IC6403`** | `UNSPECIFIED_HPF_IC` | Unknown | p.21 (24) | Prophet-6 HPF circuit IC (between `IC6402` and `IC6404`) |
| **`IC6404`** | `UNSPECIFIED_HPF_IC` | Unknown | p.21 (24) | Prophet-6 HPF circuit IC |
| **`IC6600`** | `AK4452VN / AK4452AN` | AKM | p.4, 9, 10, 21, 46 (7, 12, 13, 24, 49) | 2-channel Headphone DAC (`AUD5_TXD` `ADAT_HP` I2S, `I2C0 0-0012`, `ADDA_xRST`; p.4/10 list `AK4452VN`, p.46 lists `AK4452AN`) |
| **`IC6601`** | `NJM4556AD` | NJR | p.9, 10, 21 (12, 13, 24) | High-current headphone amplifier (paired with `IC6602`, `V+9HP/V-9HP`, `MUTE` -> `JA6600 PHONES`) |
| **`IC6602`** | `NJM4556AD` | NJR | p.9, 10, 21 (12, 13, 24) | High-current headphone amplifier (paired with `IC6601`, `V+9HP/V-9HP`, `MUTE` -> `JA6600 PHONES`) |
| **`IC6603`** | `NJM4580MD` | NJR | p.9, 21 (12, 24) | Dual op-amp: Headphone DAC differential buffer feeding `IC6601`/`IC6602` |
| **`RY5400`** | `VSR1008` | Relays | p.9, 10, 20 (12, 13, 23) | Master output insert/bypass relay selecting dry `IC5404` vs Analog Filter output (`GPIO5_IO05` `SEL_xDSF/THRU`, coil `Q5400` `+12V D5400`) |
| **`RY6200`** | `VSR1008` | Relays | p.9, 10 (12, 13) | Prophet-6 analog filter input selector relay (Master tap `IC5403` vs `SND` DAC `IC6002`, `GPIO5_IO05` `SEL_xDSF/THRU`) |
| **`Q5000`** | `LSAR523UB` | ROHM | p.24 (27) | PNP monitoring transistor for `V+OPA` undervoltage & `V+5A`/`V+5A_REF` overpower -> `A_FDET` via `D5000` |
| **`Q5001`** | `LSCR523UB` | ROHM | p.24 (27) | NPN monitoring transistor for `V-OPA` undervoltage -> `Q5002` base |
| **`Q5002`** | `LSAR523UB` | ROHM | p.24 (27) | PNP monitoring transistor for `V+3R3A` overpower & `V-OPA` fault -> `A_FDET` via `D5001` |
| **`Q5400`** | `UNSPECIFIED_RELAY_DRV` | Unknown | p.20 (23) | Relay driver transistor for `RY5400` (`+12V D5400`) |
| **`D5000`** | `DA2J101` | Panasonic | p.24 (27) | Fault detection OR diode from `Q5000` -> `A_FDET` (`CN5001 pin 13`) |
| **`D5001`** | `DA2J101` | Panasonic | p.24 (27) | Fault detection OR diode from `Q5002` -> `A_FDET` (`CN5001 pin 13`) |
| **`D5014`** | `DAN202UM` | ROHM | p.24 (27) | Dual common-cathode diode summing `V+5A` and `V+5A_REF` to `Q5000` |
| **`D5400`** | `UNSPECIFIED_DIODE` | Unknown | p.20 (23) | Relay supply/flyback diode on `RY5400` (`Anode ~ +12 V`) |

### 2.3 `DWX3867` — `LCD ASSY` (`6` Components)

| RefDes | Part Number | Manufacturer | `QRT1001` Ref (`PDF`) | Function & Bus / Pins |
| :--- | :--- | :--- | :--- | :--- |
| **`IC7000`** | `BU90R104` | ROHM | p.9, 10, 46 (12, 13, 49) | LVDS receiver converting 4-pair `LVDS0` (`N0/P0..N2/P2`, `CLKN/P`) to parallel RGB666 |
| **`IC7100`** | `R1290K103A` | Ricoh | p.4, 9, 10, 17, 46 (7, 12, 13, 20, 49) | Triple-output LCD bias DC/DC converter (`V+5R1D` -> `V+18LCD`, `V+9R6LCD`, `V-6LCD`) |
| **`IC7101`** | `BD81A04EFV-M` | ROHM | p.4, 9, 10, 17, 46 (7, 12, 13, 20, 49) | LED backlight DC/DC driver (`V+5R1D_BL` -> `V+10BL`, controlled by `LCD_PWM E19 PWM2_OUT`) |
| **`IC7300`** | `TC74LCX541FK` | Toshiba | p.9, 17 (12, 20) | Octal non-inverting 3-state bus buffer for LCD RGB666 signals (1 of 3) |
| **`IC7301`** | `TC74LCX541FK` | Toshiba | p.9, 17 (12, 20) | Octal non-inverting 3-state bus buffer for LCD RGB666 signals (2 of 3) |
| **`IC7302`** | `TC74LCX541FK` | Toshiba | p.9, 17 (12, 20) | Octal non-inverting 3-state bus buffer for LCD RGB666 signals (3 of 3) |

### 2.4 `DWX3869` — `PADB ASSY` (`10` Components)

| RefDes | Part Number | Manufacturer | `QRT1001` Ref (`PDF`) | Function & Bus / Pins |
| :--- | :--- | :--- | :--- | :--- |
| **`IC8005`** | `R5F364AENFA-U0` | Renesas | p.9–12, 24–26, 46 (12–15, 27–29, 49) | `M1 uCOM` (16 MHz M16C/65): LED matrix (`M1_GRID0..2`, `M1_SEG0..46`), `PWR/WAKE UP/ACTIVE` keys, power sequencing & `FAULT_DET` supervisor (`SCI0` ECSPI1, `SCI1` M2 master) |
| **`IC8006`** | `S-80927CNMC-G8X` | ABLIC/SII | p.9, 16, 46 (12, 19, 49) | 2.7V voltage detector / Reset IC monitoring `V+3R3E` -> `M1_xRST` (`IC8005 pin 12`) |
| **`IC8008`** | `R5F364AENFA-U0` | Renesas | p.9–10, 12–14, 27–28, 46 (12–17, 30–31, 49) | `M2 uCOM` (16 MHz M16C/65): Key matrix, 7 rotary encoders, 16 FSR pads ADC, Drive/HPF/MVR ADCs, **`DSX1128` 4-wire resistive touch ADC** (`SCI0` ECSPI1 CS1, `SCI1` M1 slave) |
| **`IC7701`** | `UNSPECIFIED_SPI_BUF` | Unknown (Buffer) | p.19 (22) | CDC SPI level/bus buffer IC (1 of 3: between `CN8011` `ECSPI3` and `CN8003` `CDC ASSY`) |
| **`IC8001`** | `UNSPECIFIED_SPI_BUF` | Unknown (Buffer) | p.19 (22) | CDC SPI level/bus buffer IC (2 of 3) |
| **`IC8002`** | `UNSPECIFIED_SPI_BUF` | Unknown (Buffer) | p.19 (22) | CDC SPI level/bus buffer IC (3 of 3) |
| **`Q8043`** | `UNSPECIFIED_PWR_SW_TR` | Unknown | p.19 (22) | CDC sensor power switch transistor controlled by `iMX_CDC_Pcon` (`P20 GPIO4_IO25`) -> `V+3R3D` to `CN8003 pin 9` |
| **`Q8057`** | `UNSPECIFIED_TP_TR` | Unknown | p.13, 19 (16, 22) | `DSX1128` 4-wire resistive touch drive/bias transistor (`IC8008` pins `71/72/76/77`: `AD_TPY_S`, `AD_TPX_S`, `SEL_V_TPY`, `SEL_V_TPX`) |
| **`Q8061`** | `UNSPECIFIED_SHUNT_TR` | Unknown | p.19 (22) | `DSX1128` touch panel shunt transistor (1 of 2, `IC8008 pin 78` `Shunt`) |
| **`Q8062`** | `UNSPECIFIED_SHUNT_TR` | Unknown | p.19 (22) | `DSX1128` touch panel shunt transistor (2 of 2, `IC8008 pin 78` `Shunt`) |

### 2.5 `DWX3873` (`CDC ASSY`), `DWX3875` (`DSF ASSY`), and `DWX3876` (`STBY ASSY`) (`3` Components)

| RefDes | Part Number | Manufacturer | PCB | `QRT1001` Ref (`PDF`) | Function & Bus / Pins |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`IC7700`** | `AD7147ACPZ500RL7` | Analog Devices | `DWX3873` | p.4, 9, 10, 19, 46 (7, 12, 13, 22, 49) | 13-channel Capacitance-to-Digital Converter (CDC) for Touch Strip (`ECSPI3`: `SCLK P24`, `MOSI P22`, `MISO P23`, `SS0 P21`, `CDC_INT R24`, `CDC_Pcon P20`) |
| **`IC6900`** | `UNSPECIFIED_CV_IC` | Unknown | `DWX3875` | p.21 (24) | `LPF_FREQ_CV` conditioning/driver circuit (`+4.1 V` to `+4.8 V` -> `CN6901 pin 2` -> `CN5002 pin 2`) |
| **`D9201`** | `WAKE_UP_LED_RED` | Unknown | `DWX3876` | p.24 (27) | WAKE UP indicator LED (blinks red via `LED_STBY` `CN9200 pin 2` when `FAULT_DET` triggers) |

---

## 3. All `20` Inter-Board & Internal LCD `CN*` Connectors (`QRT1001 p.8`, `PDF p.11`)

### 3.1 Master Connector Index

| Link ID | From (`PCB / Connector / Part No`) | To (`PCB / Connector / Part No`) | Harness / Pitch / Length | Pins |
| :--- | :--- | :--- | :--- | :---: |
| `MAIN_IO_AUDIO` | `DWX3864` `CN3` (`21R-1.25FJ`) | `DWX3865` `CN5000` (`21P-1.25FJ`) | BtoB (`P=1.25 mm`) | 21 |
| `MAIN_IO_CTRL_PWR` | `DWX3864` `CN4` (`21R-1.25FJ`) | `DWX3865` `CN5001` (`21P-1.25FJ`) | BtoB (`P=1.25 mm`) | 21 |
| `MAIN_USBA` | `DWX3864` `CN3501` (`AKM7101-B`) | `DWX3868` `CN7601` (`AKN7067-B`) | BtoB | 11 |
| `MAIN_PADB` | `DWX3864` `CN1` (`VKN1436-A`) | `DWX3869` `CN8011` (`VKN1436-A`) | FFC `DDD1753-A` (`P=1.0 mm`, `L=285 mm`) | 32 |
| `MAIN_LCD` | `DWX3864` `CN2` (`VKN1434-A`) | `DWX3867` `CN7000` (`VKN1434-A`) | FFC `DDD1754-A` (`P=1.0 mm`, `L=150 mm`) | 30 |
| `IO_MVR` | `DWX3865` `CN5600` (`AKM7101-B`) | `DWX3866` `CN6800` (`AKN7067-B`) | BtoB | 11 |
| `IO_PADB_MVR` | `DWX3865` `CN5601` (`VKN1409-A`) | `DWX3869` `CN8002` (`VKN1409-A`) | FFC `DDD1763-A` (`P=1.0 mm`, `L=185 mm`) | 4 |
| `IO_DSF` | `DWX3865` `CN5002` (`VKN1412-A`) | `DWX3875` `CN6901` (`VKN1239-A`) | FFC `DDD1765-A` (`P=1.0 mm`, `L=190 mm`) | 8 |
| `DSF_PADB` | `DWX3875` `CN6900` (`VKN1241-A`) | `DWX3869` `CN8005` (`VKN1414-A`) | FFC `DDD1533-A` (`P=1.0 mm`, `L=55 mm`) | 10 |
| `PADB_LCD` | `DWX3869` `CN8012` (`VKN1427-A`) | `DWX3867` `CN7500` (`VKN1427-A`) | FFC `DDD1755-A` (`P=1.0 mm`, `L=50 mm`) | 23 |
| `LCD_STBY` | `DWX3867` `CN7501` (`VKN1409-A`) | `DWX3876` `CN9200` (`VKN1235-A`) | FFC `DDD1756-A` (`P=1.0 mm`, `L=55 mm`) | 4 |
| `MODE_PADB` | `DWX3878` `CN9400` (`VKN1410-A`) | `DWX3869` `CN8013` (`VKN1410-A`) | FFC `DDD1762-A` (`P=1.0 mm`, `L=38 mm`) | 6 |
| `CDC_PADB` | `DWX3873` `CN7700` (`VKN1413-A`) | `DWX3869` `CN8003` (`VKN1413-A`) | FFC `DDD1761-A` (`P=1.0 mm`, `L=55 mm`) | 9 |
| `PADB_SEQ1` | `DWX3869` `CN8007` (`VKN1425-A`) | `DWX3870` `CN7800` (`VKN1425-A`) | FFC `DDD1759-A` (`P=1.0 mm`, `L=70 mm`) | 21 |
| `PADB_SEQ2` | `DWX3869` `CN8008` (`VKN1425-A`) | `DWX3871` `CN9700` (`VKN1425-A`) | FFC `DDD1760-A` (`P=1.0 mm`, `L=150 mm`) | 21 |
| `PADB_PARA` | `DWX3869` `CN8006` (`VKN1434-A`) | `DWX3874` `CN9000` (`VKN1261-A`) | FFC `DDD1757-A` (`P=1.0 mm`, `L=55 mm`) | 30 |
| `PARA_BAR` | `DWX3874` `CN9001` (`VKN1272-A`) | `DWX3872` `CN8900` (`VKN1416-A`) | FFC `DDD1758-A` (`P=1.0 mm`, `L=105 mm`) | 12 |
| `LCD_TOUCH_DSX1128` | `DWX3867` `CN7502` (`CKS6625-A`) | `DSX1128-A` 4-Wire Touch `Tail` | Direct FFC tail (lock) | 4 |
| `LCD_BACKLIGHT` | `DWX3867` `CN7100` (`CKS4428-A`) | `CWX4352-A` `Backlight Cable` | 2-wire cable | 2 |
| `LCD_TFT_CWX4352` | `DWX3867` `CN7300` (`CKS6646-A`) | `CWX4352-A` `Panel FPC` | Direct FPC (lock) | 60 |

### 3.2 Pin-by-Pin Connector Tables (`[OBSERVED-SCHEMATIC]`)

#### 1. `MAIN_IO_AUDIO`: `DWX3864 CN3` (`21R-1.25FJ`) ↔ `DWX3865 CN5000` (`21P-1.25FJ`)

| `CN3` | `CN5000` | Signal | `CN3` | `CN5000` | Signal | `CN3` | `CN5000` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `1` | `GNDD` | `8` | `8` | `ADAT_DSF_RTN` | `15` | `15` | `GNDD` |
| `2` | `2` | `ADAT_OUTPUT` | `9` | `9` | `GNDD` | `16` | `16` | `LRCK_TDM` |
| `3` | `3` | `GNDD` | `10` | `10` | `ADAT_INPUT` | `17` | `17` | `GNDD` |
| `4` | `4` | `ADAT_HP` | `11` | `11` | `GNDD` | `18` | `18` | `BCK_TDM` |
| `5` | `5` | `GNDD` | `12` | `12` | `LRCK_I2S` | `19` | `19` | `GNDD` |
| `6` | `6` | `ADAT_DSF_SND` | `13` | `13` | `GNDD` | `20` | `20` | `MCK` |
| `7` | `7` | `GNDD` | `14` | `14` | `BCK_I2S` | `21` | `21` | `GNDD` |

#### 2. `MAIN_IO_CTRL_PWR`: `DWX3864 CN4` (`21R-1.25FJ`) ↔ `DWX3865 CN5001` (`21P-1.25FJ`)

| `CN4` | `CN5001` | Signal | `CN4` | `CN5001` | Signal | `CN4` | `CN5001` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `1` | `L_MUTE` | `8` | `8` | `GNDD` | `15` | `15` | `GNDD` |
| `2` | `2` | `GNDD` | `9` | `9` | `V+3R3D_CLK` | `16` | `16` | `iMX_IDAC_MOSI` |
| `3` | `3` | `V-12A` | `10` | `10` | `LMT_CONT` | `17` | `17` | `GNDD` |
| `4` | `4` | `V-12A` | `11` | `11` | `SEL_xTHRU/DSF` | `18` | `18` | `iMX_IDAC_SCLK` |
| `5` | `5` | `GNDD` | `12` | `12` | `ADDA_xRST` | `19` | `19` | `GNDD` |
| `6` | `6` | `V+12A` | `13` | `13` | `A_FDET` | `20` | `20` | `iMX_DAC_SCL` |
| `7` | `7` | `V+12A` | `14` | `14` | `iMX_IDAC_xCS` | `21` | `21` | `iMX_DAC_SDA` |

#### 3. `MAIN_USBA`: `DWX3864 CN3501` (`AKM7101-B`) ↔ `DWX3868 CN7601` (`AKN7067-B`)

| `CN3501` | `CN7601` | Signal | `CN3501` | `CN7601` | Signal | `CN3501` | `CN7601` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `1` | `V+5R2D_USBA` | `5` | `5` | `GNDD_USBA` | `9` | `9` | `USBA_DP` |
| `2` | `2` | `V+5R2D_USBA` | `6` | `6` | `GNDD_USBA` | `10` | `10` | `GNDD_USBA` |
| `3` | `3` | `V+5R2D_USBA` | `7` | `7` | `USBA_DN` | `11` | `11` | `GNDD_USBA` |
| `4` | `4` | `GNDD_USBA` | `8` | `8` | `GNDD_USBA` | — | — | — |

#### 4. `MAIN_PADB`: `DWX3864 CN1` (`VKN1436-A`) ↔ `DWX3869 CN8011` (`VKN1436-A`) — `DDD1753-A`

| `CN1` | `CN8011` | Signal | `CN1` | `CN8011` | Signal | `CN1` | `CN8011` | Signal | `CN1` | `CN8011` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `32` | `V+3R3E` | `9` | `24` | `GNDD` | `17` | `16` | `V+12A_CONT` | `25` | `8` | `iMX_M_MOSI` |
| `2` | `31` | `GNDD` | `10` | `23` | `iMX_CDC_MISO` | `18` | `15` | `V+12SW_CONT` | `26` | `7` | `GNDD` |
| `3` | `30` | `iMX_CDC_xINT` | `11` | `22` | `GNDD` | `19` | `14` | `xMUTE` | `27` | `6` | `iMX_M_SCLK` |
| `4` | `29` | `iMX_CDC_xCS` | `12` | `21` | `iMX_CDC_Pcon` | `20` | `13` | `FAULT_DET` | `28` | `5` | `GNDD` |
| `5` | `28` | `GNDD` | `13` | `20` | `M1_UD_RST` | `21` | `12` | `iMX_M1_xCS` | `29` | `4` | `iMX_M2_xCS` |
| `6` | `27` | `iMX_CDC_SCLK` | `14` | `19` | `xAC_OFF` | `22` | `11` | `GNDD` | `30` | `3` | `iMX_M2_xINT` |
| `7` | `26` | `GNDD` | `15` | `18` | `iMX_M1_xINT` | `23` | `10` | `iMX_M_MISO` | `31` | `2` | `PWRSW_xON` |
| `8` | `25` | `iMX_CDC_MOSI` | `16` | `17` | `IMX_RST` | `24` | `9` | `GNDD` | `32` | `1` | `GNDD` |

#### 5. `MAIN_LCD`: `DWX3864 CN2` (`VKN1434-A`) ↔ `DWX3867 CN7000` (`VKN1434-A`) — `DDD1754-A`

| `CN2` | `CN7000` | Signal | `CN2` | `CN7000` | Signal | `CN2` | `CN7000` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `30` | `GND_LED` | `11` | `20` | `GNDD` | `21` | `10` | `LVDS_CLKN` |
| `2` | `29` | `V+5R1D` | `12` | `19` | `GNDD` | `22` | `9` | `LVDS_CLKP` |
| `3` | `28` | `V+5R1D` | `13` | `18` | `LVDS_N1` | `23` | `8` | `GNDD` |
| `4` | `27` | `GND_LED` | `14` | `17` | `LVDS_P1` | `24` | `7` | `GNDD` |
| `5` | `26` | `V+3R3D` | `15` | `16` | `GNDD` | `25` | `6` | `GNDD` |
| `6` | `25` | `V+3R3D` | `16` | `15` | `GNDD` | `26` | `5` | `GNDD` |
| `7` | `24` | `LCD_xRST` | `17` | `14` | `LVDS_N2` | `27` | `4` | `GNDD` |
| `8` | `23` | `GNDD` | `18` | `13` | `LVDS_P2` | `28` | `3` | `LCD_PWM` |
| `9` | `22` | `LVDS_N0` | `19` | `12` | `GNDD` | `29` | `2` | `GND_BL` |
| `10` | `21` | `LVDS_P0` | `20` | `11` | `GNDD` | `30` | `1` | `V+5R1_BL` |

#### 6. `IO_MVR`: `DWX3865 CN5600` (`AKM7101-B`) ↔ `DWX3866 CN6800` (`AKN7067-B`)

| `CN5600` | `CN6800` | Signal | `CN5600` | `CN6800` | Signal | `CN5600` | `CN6800` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `1` | `MasL_OUT` | `5` | `5` | `MasR_IN` | `9` | `9` | `V+3R3D_REF` |
| `2` | `2` | `GNDA` | `6` | `6` | `GNDA` | `10` | `10` | `AD_MVR` |
| `3` | `3` | `MasR_OUT` | `7` | `7` | `MasL_IN` | `11` | `11` | `GNDD_REF` |
| `4` | `4` | `GNDA` | `8` | `8` | `GNDA` | — | — | — |

#### 7. `IO_PADB_MVR`: `DWX3865 CN5601` (`VKN1409-A`) ↔ `DWX3869 CN8002` (`VKN1409-A`) — `DDD1763-A`

| `CN5601` | `CN8002` | Signal |
| :---: | :---: | :--- |
| `4` | `1` | `GNDD_REF` |
| `3` | `2` | `GNDD_REF` |
| `2` | `3` | `AD_MVR` |
| `1` | `4` | `V+3R3D_REF` |

#### 8. `IO_DSF`: `DWX3865 CN5002` (`VKN1412-A`) ↔ `DWX3875 CN6901` (`VKN1239-A`) — `DDD1765-A`

| `CN5002` | `CN6901` | Signal | `CN5002` | `CN6901` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `1` | `LPF_RES_BOOST_CV` | `5` | `5` | `GNDA` |
| `2` | `2` | `LPF_FREQ_CV` | `6` | `6` | `GNDA` |
| `3` | `3` | `V+OPA_DSF` | `7` | `7` | `V-OPA_DSF` |
| `4` | `4` | `GNDA` | `8` | `8` | `V+5A_DSF` |

#### 9. `DSF_PADB`: `DWX3875 CN6900` (`VKN1241-A`) ↔ `DWX3869 CN8005` (`VKN1414-A`) — `DDD1533-A`

| `CN6900` | `CN8005` | Signal | `CN6900` | `CN8005` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- |
| `10` | `10` | `V+3R3D_REF` | `5` | `5` | `V+5R1_LED` |
| `9` | `9` | `AD_HPFCV` | `4` | `4` | `NC` |
| `8` | `8` | `AD_DRIVE` | `3` | `3` | `LED_CLIP` |
| `7` | `7` | `GNDD` | `2` | `2` | `KEY_ACTIVE` |
| `6` | `6` | `GNDD_REF` | `1` | `1` | `LED_ACTIVE` |

#### 10. `PADB_LCD`: `DWX3869 CN8012` (`VKN1427-A`) ↔ `DWX3867 CN7500` (`VKN1427-A`) — `DDD1755-A`

| `CN8012` | `CN7500` | Signal | `CN8012` | `CN7500` | Signal | `CN8012` | `CN7500` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `23` | `GND_LED` | `9` | `15` | `M2_G2` | `17` | `7` | `AD_TPX` |
| `2` | `22` | `V+5R1_LED` | `10` | `14` | `M2_G3` | `18` | `6` | `AD_TPY` |
| `3` | `21` | `V+5R1_LED` | `11` | `13` | `M2_S0` | `19` | `5` | `V_TPY` |
| `4` | `20` | `GND_LED` | `12` | `12` | `GNDD` | `20` | `4` | `GNDD` |
| `5` | `19` | `V+3R3D` | `13` | `11` | `ENC_S0` | `21` | `3` | `KEY_STBY` |
| `6` | `18` | `V+3R3D` | `14` | `10` | `ENC_S1` | `22` | `2` | `LED_USBCN` |
| `7` | `17` | `GNDD` | `15` | `9` | `GNDD` | `23` | `1` | `LED_STBY` |
| `8` | `16` | `M2_G1` | `16` | `8` | `V_TPX` | — | — | — |

#### 11. `LCD_STBY`: `DWX3867 CN7501` (`VKN1409-A`) ↔ `DWX3876 CN9200` (`VKN1235-A`) — `DDD1756-A`

| `CN7501` | `CN9200` | Signal |
| :---: | :---: | :--- |
| `4` | `4` | `KEY_STBY` |
| `3` | `3` | `GNDD` |
| `2` | `2` | `LED_STBY` |
| `1` | `1` | `GNDD` |

#### 12. `MODE_PADB`: `DWX3878 CN9400` (`VKN1410-A`) ↔ `DWX3869 CN8013` (`VKN1410-A`) — `DDD1762-A`

| `CN9400` | `CN8013` | Signal | `CN9400` | `CN8013` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- |
| `6` | `1` | `M1_GRID0_MODE` | `3` | `4` | `M1_SEG1_MODE` |
| `5` | `2` | `M1_GRID1_MODE` | `2` | `5` | `M1_SEG6` |
| `4` | `3` | `M1_GRID2_MODE` | `1` | `6` | `GND_LED_2` |

#### 13. `CDC_PADB`: `DWX3873 CN7700` (`VKN1413-A`) ↔ `DWX3869 CN8003` (`VKN1413-A`) — `DDD1761-A`

| `CN7700` | `CN8003` | Signal | `CN7700` | `CN8003` | Signal | `CN7700` | `CN8003` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `9` | `1` | `CDC_INT` | `6` | `4` | `CDC_SCK` | `3` | `7` | `GNDD` |
| `8` | `2` | `CDC_xCS` | `5` | `5` | `GNDD` | `2` | `8` | `CDC_SDO` |
| `7` | `3` | `GNDD` | `4` | `6` | `CDC_SDI` | `1` | `9` | `V+3R3D` |

#### 14. `PADB_SEQ1`: `DWX3869 CN8007` (`VKN1425-A`) ↔ `DWX3870 CN7800` (`VKN1425-A`) — `DDD1759-A`

| `CN8007` | `CN7800` | Signal | `CN8007` | `CN7800` | Signal | `CN8007` | `CN7800` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `21` | `1` | `GNDD` | `14` | `8` | `GND_LED` | `7` | `15` | `GNDD` |
| `20` | `2` | `M1_SEG34` | `13` | `9` | `M1_G1_SEQ1` | `6` | `16` | `M2_SEG5` |
| `19` | `3` | `M1_SEG32` | `12` | `10` | `M1_G2_SEQ1` | `5` | `17` | `M2_EG4` (silkscreen typo for `M2_SEG4`) |
| `18` | `4` | `M1_SEG33` | `11` | `11` | `M1_G0_SEQ1` | `4` | `18` | `M2_GRID3` |
| `17` | `5` | `M1_SEG36` | `10` | `12` | `M1_SEG30` | `3` | `19` | `M2_GRID2` |
| `16` | `6` | `M1_SEG35` | `9` | `13` | `M1_SEG31` | `2` | `20` | `M2_GRID1` |
| `15` | `7` | `M1_SEG37` | `8` | `14` | `M1_SEG29` | `1` | `21` | `M2_GRID0` |

#### 15. `PADB_SEQ2`: `DWX3869 CN8008` (`VKN1425-A`) ↔ `DWX3871 CN9700` (`VKN1425-A`) — `DDD1760-A`

| `CN8008` | `CN9700` | Signal | `CN8008` | `CN9700` | Signal | `CN8008` | `CN9700` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `21` | `1` | `GNDD` | `14` | `8` | `GND_LED` | `7` | `15` | `GNDD` |
| `20` | `2` | `M1_SEQ43` (`M1_SEG43`) | `13` | `9` | `M1_G1_SEQ2` | `6` | `16` | `M2_SEG7` |
| `19` | `3` | `M1_SEQ41` (`M1_SEG41`) | `12` | `10` | `M1_G2_SEQ2` | `5` | `17` | `M2_SEG6` |
| `18` | `4` | `M1_SEQ42` (`M1_SEG42`) | `11` | `11` | `M1_G0_SEQ2` | `4` | `18` | `M2_GRID3` |
| `17` | `5` | `M1_SEQ45` (`M1_SEG45`) | `10` | `12` | `M1_SEG39` | `3` | `19` | `M2_GRID2` |
| `16` | `6` | `M1_SEQ44` (`M1_SEG44`) | `9` | `13` | `M1_SEG40` | `2` | `20` | `M2_GRID1` |
| `15` | `7` | `M1_SEQ46` (`M1_SEG46`) | `8` | `14` | `M1_SEG38` | `1` | `21` | `M2_GRID0` |

#### 16. `PADB_PARA`: `DWX3869 CN8006` (`VKN1434-A`) ↔ `DWX3874 CN9000` (`VKN1261-A`) — `DDD1757-A`

| `CN8006` | `CN9000` | Signal | `CN8006` | `CN9000` | Signal | `CN8006` | `CN9000` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `30` | `30` | `Enc_P3_1` | `20` | `20` | `Enc_P5_0` | `10` | `10` | `M1_G0` |
| `29` | `29` | `Enc_P2_0` | `19` | `19` | `M2_S8` | `9` | `9` | `M2_G0` |
| `28` | `28` | `Enc_P3_0` | `18` | `18` | `Enc_P6_1` | `8` | `8` | `M1_S28` |
| `27` | `27` | `Enc_P2_1` | `17` | `17` | `M1_S27` | `7` | `7` | `M2_S3` |
| `26` | `26` | `Enc_P4_1` | `16` | `16` | `Enc_P6_0` | `6` | `6` | `M2_S26` (likely `M1_S26`) |
| `25` | `25` | `Enc_P1_0` | `15` | `15` | `M2_G3` | `5` | `5` | `M2_S2` |
| `24` | `24` | `Enc_P4_0` | `14` | `14` | `M1_G2` | `4` | `4` | `M1_S25` |
| `23` | `23` | `Enc_P1_1` | `13` | `13` | `M2_G2` | `3` | `3` | `V+5R1_LED` |
| `22` | `22` | `Enc_P5_1` | `12` | `12` | `M1_G1` | `2` | `2` | `M1_S24` |
| `21` | `21` | `GNDD` | `11` | `11` | `M2_G1` | `1` | `1` | `GND_LED` |

#### 17. `PARA_BAR`: `DWX3874 CN9001` (`VKN1272-A`) ↔ `DWX3872 CN8900` (`VKN1416-A`) — `DDD1758-A`

| `CN9001` | `CN8900` | Signal | `CN9001` | `CN8900` | Signal | `CN9001` | `CN8900` | Signal |
| :---: | :---: | :--- | :---: | :---: | :--- | :---: | :---: | :--- |
| `1` | `12` | `M2_GRID2` | `5` | `8` | `M2_GRID0` | `9` | `4` | `GND_LED` |
| `2` | `11` | `M2_GRID3` | `6` | `7` | `GNDD` | `10` | `3` | `M1_S28_BAR` |
| `3` | `10` | `M2_GRID1` | `7` | `6` | `NC` | `11` | `2` | `M1_G1_BAR` |
| `4` | `9` | `M2_SEG8` | `8` | `5` | `M1_S27_BAR` | `12` | `1` | `M1_G0_BAR` |

#### 18. `LCD_TOUCH_DSX1128`: `DWX3867 CN7502` (`CKS6625-A`) ↔ `DSX1128-A` 4-Wire Resistive Tail

Routed via `DWX3867 CN7500` → `DWX3869 CN8012` pins `16..19` → `M2 uCOM IC8008` pins `71` (`AD_TPY_S`), `72` (`AD_TPX_S`), `76` (`SEL_V_TPY`), `77` (`SEL_V_TPX`), `78` (`Shunt`) + `Q8057`/`Q8061`/`Q8062`.

| `CN7502` Pin | Tail Pin | Signal |
| :---: | :---: | :--- |
| `1` | `1` | `YT` |
| `2` | `2` | `XR` |
| `3` | `3` | `YB` |
| `4` | `4` | `XL` |

#### 19. `LCD_BACKLIGHT`: `DWX3867 CN7100` (`CKS4428-A`) ↔ `CWX4352-A` Backlight Cable

| `CN7100` Pin | Cable Pin | Signal |
| :---: | :---: | :--- |
| `1` | `1` | `Anode` |
| `2` | `2` | `Cathode` |

#### 20. `LCD_TFT_CWX4352`: `DWX3867 CN7300` (`CKS6646-A`) ↔ `CWX4352-A` Panel FPC (`60` Pins)

| Pin | Signal | Pin | Signal | Pin | Signal | Pin | Signal | Pin | Signal |
| :---: | :--- | :---: | :--- | :---: | :--- | :---: | :--- | :---: | :--- |
| `1` | `NC` | `13` | `V7` | `25` | `VCC` | `37` | `B4` | `49` | `G0` |
| `2` | `GND` | `14` | `V8` | `26` | `SHLR` | `38` | `B3` | `50` | `R7` |
| `3` | `VGL` | `15` | `V9` | `27` | `STBYB` | `39` | `B2` | `51` | `R6` |
| `4` | `VCC` | `16` | `V10` | `28` | `RSTB` | `40` | `B1` | `52` | `R5` |
| `5` | `VGH` | `17` | `NC` | `29` | `MODE` | `41` | `B0` | `53` | `R4` |
| `6` | `NC` | `18` | `NC` | `30` | `VSD` | `42` | `G7` | `54` | `R3` |
| `7` | `V1` | `19` | `DITH` | `31` | `HSD` | `43` | `G6` | `55` | `R2` |
| `8` | `V2` | `20` | `VCOM` | `32` | `DE` | `44` | `G5` | `56` | `R1` |
| `9` | `V3` | `21` | `AVDD` | `33` | `DCLK` | `45` | `G4` | `57` | `R0` |
| `10` | `V4` | `22` | `AGND` | `34` | `B7` | `46` | `G3` | `58` | `VCC` |
| `11` | `V5` | `23` | `GND` | `35` | `B6` | `47` | `G2` | `59` | `AVDD` |
| `12` | `V6` | `24` | `UPDN` | `36` | `B5` | `48` | `G1` | `60` | `AGND` |

---

## 4. Hidden Debug Pads & Test Needles (`DWX3864` & `DWX3869`)

`[OBSERVED-SCHEMATIC]` `QRT1001` exposes unpopulated factory debug interfaces and test needles on `DWX3864` (`MAIN ASSY`) and `DWX3869` (`PADB ASSY`):

| PCB | Interface | Exact BGA Pins / Pads (`QRT1001`) | `QRT1001` Ref (`PDF`) |
| :--- | :--- | :--- | :--- |
| **`DWX3864`** | **`uSDHC2` (SD Card for Debugging)** | `T1` (`SD2_WP`), `R6` (`SD2_CD_B`), `F19` (`SD2_CMD`), `C21` (`SD2_CLK`), `A22` (`SD2_DATA0`), `E20` (`SD2_DATA1`), `A23` (`SD2_DATA2`), `B22` (`SD2_DATA3`) | p.31, 33 (34, 36) |
| **`DWX3864`** | **`JTAG`** | `H6` (`JTAG_MOD`, PD 4.7 kOhm), `H5` (`JTAG_TCK`), `G5` (`JTAG_TDI`), `G6` (`JTAG_TDO`), `C3` (`JTAG_TMS`), `C2` (`JTAG_TRSTB`) | p.29 (32) |
| **`DWX3864`** | **`UART1` Console (`/dev/ttymxc0`)** | `M1` (`UART1_TX_DATA`), `M3` (`UART1_RX_DATA`) — 115,200 8N1 | p.29 (32) |
| **`DWX3864`** | **`GPIO6_IO00` / `GPIO6_IO01`** | `M4` (`debug 6_0`), `M5` (`debug 6_1`) — Debugging LED / Check needle | p.29 (32) |
| **`DWX3864`** | **SoC Check Needles (Test Points)** | `D12` (`ONOFF`), `E11` (`TAMPER`), `N21/R25/R23/R20/U25` (`AUD5/6` reserve), `W24` (`GPIO5_IO17`), `T2` (`GPIO1_IO09 wdog1`), `W5/U7/U6` (`GPIO4`), `A21/F18` (`GPIO1_IO16/21`), `B8` (`USB_OTG_CHD_B`), `E10/F10/D10` (`USB_H1`) | p.29–35 (32–38) |
| **`DWX3869`** | **`M2 uCOM` (`IC8008`) Debug Ports** | Pin `3` (`Debug2-1 P9_4`, prototype rework judgment), Pin `4` (`Debug2-2 P9_3`), Pin `79` (`DebugM2_4 P1_1` debugging needle) | p.27–28 (30–31) |
| **`DWX3869`** | **`M1 uCOM` (`IC8005`) Check Needle** | Pin `41` (`P5_5 RESERVE` check needle) | p.25 (28) |

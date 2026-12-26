# Dave Smith Instruments (Prophet-6) Analog Filter Specification

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `EP085_Main_R` / kernel static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `--dsi-probe v2` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

The Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) integrates an authentic stereo analog filter stage designed with Dave Smith Instruments (Sequential), derived from the Prophet-6 synthesizer architecture: a **4-pole 24 dB/oct resonant low-pass filter (LPF)** in series with a **2-pole 12 dB/oct high-pass filter (HPF)** `[OBSERVED-SCHEMATIC]`.

---

## 1. Complete Analog & Digital Signal Chain (`DWX3865` + `DWX3875`)

Schematic verification (`QRT1001 p.9, p.20-21`) and live `--dsi-probe v2` testing establish the exact end-to-end hardware chain `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`:

```mermaid
flowchart LR
    subgraph SEND["Digital Send & Master Tap (DWX3865)"]
        AK4458["IC5400 AK4458VN -> IC5403 NJM4580MD"]
        DRY["IC5404 NJM4580MD (Dry Master Path)"]
        AK4452["IC6000 AK4452VN (0-0013 AUD6_TXD) -> IC6002 NJM4580MD"]
    end

    subgraph RELAYS["Dual VSR1008 Relay Architecture (GPIO5_IO05 Pin 133)"]
        RY6200["RY6200 VSR1008 (Input Selector: Master Tap vs DSF Send)"]
        RY5400["RY5400 VSR1008 (Output Insert/Bypass: Dry IC5404 vs Filter, Q5400 +12V D5400)"]
    end

    subgraph ANALOG["Prophet-6 Analog Filter Core"]
        LPF["LPF 24 dB/oct (IC6203 pins 1/7 Obs A37) <- IC6900 DWX3875 Pots (+4.1..+4.8V)"]
        DAC7811["IC6400 DAC7811IDGS (/dev/dac_spi4.0) -> IC6401 NJMOP1772E (pin 1 ~0V Obs A38)"]
        HPF["HPF 12 dB/oct (IC6402 pins 1/7 Obs A39 -> IC6403 -> IC6404)"]
        LMT["Limiter Circuit (GPIO5_IO06 Pin 134 LMT_xOFF -> IC5202 NJM4580MD)"]
        AK5386["ATT -> IC6001 AK5386VT (DSF Return ADC AUD6_RXD)"]
    end

    AK4458 --> DRY --> RY5400
    AK4458 -->|"Master Send Tap"| RY6200
    AK4452 -->|"DSF Send"| RY6200
    RY6200 --> LPF --> HPF
    DAC7811 -->|"HPF_FREQ_CV"| HPF
    HPF --> RY5400 -->|"IC5600 -> VR6800 MVR -> IC5601"| MAIN["OUT 1-2 / MASTER"]
    HPF --> AK5386
    LMT -.->|"Input Limiter Control"| AK5386
```

### Physical Controls & Asymmetric Topology

| Panel Control (`DWX3875 DSF ASSY`) | Electronic Type | Signal Path & Mechanism | Software Requirement |
| :--- | :--- | :--- | :--- |
| **`LOW PASS CUTOFF`** | Direct analog pot | Drives `LPF_FREQ_CV` (`+4.1 V .. +4.8 V`, `Obs A34` via `IC6900`) into `IC6203` (`Obs A37`) `[OBSERVED-SCHEMATIC]`. | **Zero software needed** once `RY6200`/`RY5400` (`GPIO5_IO05 = 0`) and `hw:ak4452audio,1` are active. |
| **`RESONANCE`** | Direct analog pot | Feeds `LPF_RES_BOOST_CV` directly over `CN6901 -> CN5002` `[OBSERVED-SCHEMATIC]`. | **Zero software needed**. |
| **`HIGH PASS CUTOFF`** | 10-bit digital pot | Read on `M2 uCOM (IC8008)` `AD5` $\rightarrow$ `RX[0x2A..0x2B]` (`1023 - raw`) `[OBSERVED-FW-STATIC]`. | **Mandatory CV daemon:** maps via exponential LUT (`4..3276`) to `/dev/dac_spi4.0` (`IC6400 DAC7811IDGS` $\rightarrow$ `IC6401 NJMOP1772E` `HPF_FREQ_CV`) `[OBSERVED-SCHEMATIC]`. |
| **`DRIVE`** | 10-bit digital pot | Read on `M2 uCOM (IC8008)` `AD7` $\rightarrow$ `RX[0x26..0x27]` (`1023 - raw`) `[OBSERVED-FW-STATIC]`. | **Mandatory DSP pre-gain:** drives digital gain before `IC6000` + `500 ms` `ClipMeter` on `OVER` LED (`TX[101] bit 1`) `[OBSERVED-FW-STATIC]`. |
| **`ACTIVE` Button** | Momentary switch | Button `ID 0x0F` (`DaveSmithController`) toggles `GPIO5_IO05` (`Pin 133 SEL_xDSF/THRU`) `[OBSERVED-FW-STATIC]`. | **Mandatory GPIO:** `0` = Filter inserted (`RY6200`+`RY5400` engaged), `1` = `THRU` bypass `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`. |

---

## 2. HPF CV Interface (`/dev/dac_spi4.0` $\rightarrow$ `IC6400 DAC7811IDGS` + `IC6401 NJMOP1772E`)

- **Linux Device Node:** `/dev/dac_spi4.0` (Major `150`, Minor `0`; `ECSPI5`, `CS0`: `SCLK D20`, `MOSI B21`, `xCS C20`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`.
- **SPI Parameters:** `SPI_MODE_1` (`CPOL=0, CPHA=1`), clock `<= 1.5 MHz`, `16` bits per word, 2-byte write (`O_WRONLY`) `[OBSERVED-FW-STATIC]`.
- **I-to-V Buffer (`IC6401 NJMOP1772E`):** Converts current output from `IC6400 DAC7811IDGS` into `HPF_FREQ_CV` (`IC6401 pin 1` sits at `~0 V` virtual ground, `Obs A38`) driving `IC6402..IC6404` `[OBSERVED-SCHEMATIC]`.
- **Automatic Opcode Injection (`dac_spi.c:53, 155-156`):** Kernel driver forces upper nibble `0001` (*Load and Update DAC*) and masks bits `11..8` to `0x0F`; userspace writes raw 12-bit code in little-endian (`buf[0] = code & 0xFF`, `buf[1] = (code >> 8) & 0x0F`). Keep `DAC_TIMER_OFF` (default), otherwise `write()` returns `-EFAULT` `[OBSERVED-FW-STATIC]`.
- **Factory Calibrated Exponential LUT (`4..3276`):** `dac-probe` verified `45/45` writes (`0` errors) across calibrated range `4..3276` (`0.1%..80.0%` of 12-bit scale). Apply a `~50 ms` smoothing ramp (`alpha ~ 0.06` at `3 ms` tick) to prevent zipper noise `[OBSERVED-HW-LIVE]`, `[DERIVED]`.

---

## 3. Single-Process Atomic Streaming (`--dsi-probe v2`) & Kernel Deadlock Fix

### Eliminating the `imx-ssi.c:384` + `imx-ak4452.c` Deadlock (`ERR-09`, `MUSL-TRAP-04`)

Opening or tearing down `SSI1` (`pcmC1D0p`, clock master) and `SSI2` (`pcmC1D1p/c`, TX/RX) from separate processes—or calling `snd_pcm_link()`—triggers a fatal kernel freeze inside **`imx-ssi.c:371-392` (`:384`)** and **`imx-ak4452.c:58-84`** `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

The clean-room single-process **`--dsi-probe v2`** architecture manages all three PCM streams atomically inside one process (`44,100 Hz`, `S24_LE`, `period=256`, `3` periods, `buffer=768` frames) `[OBSERVED-HW-LIVE]`:
1. Open `pcmC1D0p` (clock master) first and keep it running silently.
2. Open `pcmC1D1p` (DSF Send) and `pcmC1D1c` (DSF Return) **unlinked** (`O_NONBLOCK`), recovering drift with `snd_pcm_forward()`.
3. Measured result on hardware: **`0` XRUNs** across `SSI1`, `TX`, and `RX` (`txEagain=0`, `rxEagain=1835`, `0` GPIO errors, `0` DAC errors) `[OBSERVED-HW-LIVE]`.

---

## 4. Empirical Hardware Characterization (`--dsi-probe v2`)

### 4.1 Latency, `180 deg` Polarity Inversion, THRU Isolation & Insertion Loss

| Probe (`44,100 Hz S24_LE`) | Frames | Total RT Lag | HW + Tick Lag | Net DAC+Analog+ADC | Polarity / Phase (`corr`) | `gain_delta_db` / Isolation |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **`thruChirp`** (`GPIO133=1` bypass) | `26,624` | `802` smp (`18.186 ms`) | `290` smp (`6.576 ms`) | — | `inverted` (`180 deg`, `-0.019473`) | **`-61.605 dB`** THRU isolation (`capPeak -72.303 dBFS`) `[OBSERVED-HW-LIVE]` |
| **`filterClick`** (`GPIO133=0` insert) | `4,096` | **`804` smp (`18.231 ms`)** | **`292` smp (`6.621 ms`)** | **`36` smp (`0.816 ms`)** | `inverted` (`180 deg`, **`-0.978413`**) | **`-0.587 dB`** passband insertion loss `[OBSERVED-HW-LIVE]` |
| **`filterChirp`** (`GPIO133=0` insert) | `26,624` | `804` smp (`18.231 ms`) | `292` smp (`6.621 ms`) | `36` smp (`0.816 ms`) | `inverted` (`180 deg`, `-0.969293`) | **`-0.654 dB`** (`ref -22.089 -> cap -22.743 dBFS`) `[OBSERVED-HW-LIVE]` |

> [!IMPORTANT]
> **Polarity & Latency Compensation:** The analog filter path inverts phase by **`180 deg`** (`corr = -0.978413`) and adds **`36` samples (`0.816 ms`)** of net converter+analog group delay (`292` samples / `6.621 ms` total hardware+tick, `804` samples / `18.231 ms` RT loop with `512`-sample TX ring delay). Software engines mixing dry/wet signals must invert wet polarity and compensate delay to prevent comb filtering `[OBSERVED-HW-LIVE]`, `[DERIVED]`.

### 4.2 `HPF CV` Sweep (`IC6400 DAC7811IDGS`, `440 Hz`, `GPIO133=0`, `GPIO134=1`)

Measured across calibrated `DAC7811` codes `4..3276`, the HPF achieves **`43.403 dB`** maximum RMS attenuation and a **`-52.147 dB`** fundamental drop (`-14.497 dBFS` $\rightarrow$ `-66.644 dBFS`) `[OBSERVED-HW-LIVE]`:

| `DAC7811` Code | Channel | `cap_rms_dbfs` | `gain_delta_db` | Fundamental (`dBFS`) | `H2` (`dB`) | `H3` (`dB`) | `THD (%)` |
| :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **`4`** (open) | `0` | `-17.707` | **`-0.697`** | `-14.497` | `-77.405` | `-82.666` | `0.0154%` |
| **`256`** | `0` | `-26.701` | `-9.692` | `-24.578` | `-44.994` | `-65.886` | `0.5650%` |
| **`512`** | `0` | `-41.045` | `-24.035` | `-38.062` | `-51.384` | `-72.549` | `0.2717%` |
| **`1024`** | `1` | `-50.604` | `-33.594` | `-50.425` | `-46.805` | `-60.263` | `0.4857%` |
| **`1500`** | `1` | `-57.449` | `-40.439` | `-56.851` | `-40.160` | `-71.368` | `1.0151%` |
| **`2048`** | `1` | `-62.416` | `-45.406` | `-61.675` | `-35.468` | `-61.068` | `1.6983%` |
| **`3276`** (closed) | `1` | `-61.109` | `-44.100` | `-66.644` | `-29.696` | `-71.608` | `3.3060%` |

### 4.3 Drive & Analog Limiter Knee (`LMT_xOFF GPIO134`, `440 Hz`, `DAC=4`)

- **`LMT=1` (`GPIO134=1`, limiter enabled):** THD `0.0074%` (`-20 dBFS`), `0.0207%` (`-12 dBFS`), `0.0607%` (`-6 dBFS`), `0.1200%` (`-3 dBFS`), **`1.1264%`** (`-1 dBFS`, fundamental `-1.587 dBFS`, peak `-1.570 dBFS`) `[OBSERVED-HW-LIVE]`.
- **`LMT=0` (`GPIO134=0`, limiter disabled):** THD `0.0212%` (`-12 dBFS`), `0.0606%` (`-6 dBFS`), `0.1201%` (`-3 dBFS`), **`1.1927%`** (`-1 dBFS`, fundamental `-1.591 dBFS`, peak `-1.561 dBFS`) `[OBSERVED-HW-LIVE]`.
- **Measured Limiter Knee:** The analog limiter threshold engages **above `-1 dBFS`** (`> -1 dBFS`), clamping rail saturation and slightly attenuating `H2`/`H3` near `0 dBFS` `[OBSERVED-HW-LIVE]`.

---

## 5. GPIO Switching & `H-05` Write-Only Guard

| Pin ID | SoC Pad (`QRT1001`) | Signal Label | Logic State & Hardware Action |
| :---: | :--- | :--- | :--- |
| **`133`** | `GPIO5_IO05` (`T23`) | `SEL_xDSF/THRU` | Drives `RY6200` + `RY5400` (`VSR1008`): **`0` = Filter Inserted**, **`1` = Bypass `THRU`** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`. |
| **`134`** | `GPIO5_IO06` (`T24`) | `LMT_xOFF/ON` | Drives `IC5202` limiter: **`1` = Limiter Enabled**, **`0` = Limiter Off** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`. |

> [!WARNING]
> **`H-05` WRITE-ONLY GUARD:** Never call `read()` on pins `133` or `134` through `/dev/gpiodrv`. `gpiodrv.c:151-178` (`chardev_read()`) forces `gpio_direction_input()`, leaving the relay/limiter control pin floating `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`. Always shadow output state in userspace RAM.

---

## 6. Standalone Clean-Room C Implementation

```c
#include <fcntl.h>
#include <stdint.h>
#include <stdbool.h>
#include <unistd.h>
#include <math.h>

#define GPIO_SEL_DSF_THRU 133 /* 0 = Active, 1 = Bypass */
#define GPIO_LMT_OFF_ON   134 /* 1 = Limiter on, 0 = Off */

static uint16_t dsf_hpf_lut[1024];
static bool     dsf_lut_initialized = false;

static void init_hpf_lut(void) {
    if (dsf_lut_initialized) return;
    for (int i = 0; i < 1024; ++i) {
        if (i <= 56) {
            dsf_hpf_lut[i] = 4u;
        } else {
            double norm = (double)(i - 56) / (1023.0 - 56.0);
            double val = 4.0 * pow(3276.0 / 4.0, norm);
            if (val > 3276.0) val = 3276.0;
            dsf_hpf_lut[i] = (uint16_t)(val + 0.5);
        }
    }
    dsf_lut_initialized = true;
}

int dsf_write_hpf_cv(int dac_fd, uint16_t code12) {
    if (code12 > 3276u) code12 = 3276u;
    if (code12 < 4u)    code12 = 4u;

    uint8_t buf[2];
    buf[0] = (uint8_t)(code12 & 0xFFu);
    buf[1] = (uint8_t)((code12 >> 8) & 0x0Fu);

    return (write(dac_fd, buf, 2) == 2) ? 0 : -1;
}

int dsf_set_routing(int gpio_fd, bool filter_enabled, bool limiter_enabled) {
    uint8_t val_filter = filter_enabled ? 0u : 1u;
    uint8_t val_limit  = limiter_enabled ? 1u : 0u;

    if (lseek(gpio_fd, (off_t)GPIO_SEL_DSF_THRU, SEEK_SET) == (off_t)-1) return -1;
    if (write(gpio_fd, &val_filter, 1) != 1) return -1;

    if (lseek(gpio_fd, (off_t)GPIO_LMT_OFF_ON, SEEK_SET) == (off_t)-1) return -1;
    if (write(gpio_fd, &val_limit, 1) != 1) return -1;

    return 0;
}

void dsf_process_pots(int dac_fd, const uint8_t rx[128], float *hpf_smoothed, float *out_drive_gain) {
    init_hpf_lut();

    uint16_t raw_drive = (uint16_t)(((uint16_t)rx[0x26] << 8) | rx[0x27]) & 0x3FFu;
    uint16_t raw_hpf   = (uint16_t)(((uint16_t)rx[0x2A] << 8) | rx[0x2B]) & 0x3FFu;

    uint16_t pot_drive = (uint16_t)(1023u - raw_drive);
    uint16_t pot_hpf   = (uint16_t)(1023u - raw_hpf);

    *out_drive_gain = 1.0f + 3.0f * ((float)pot_drive / 1023.0f);

    uint16_t target_code = dsf_hpf_lut[pot_hpf];
    const float alpha = 0.06f; /* ~50 ms smoothing at 3 ms SPI tick */
    *hpf_smoothed += alpha * ((float)target_code - *hpf_smoothed);

    dsf_write_hpf_cv(dac_fd, (uint16_t)(*hpf_smoothed + 0.5f));
}
```

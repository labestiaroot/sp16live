# Audio Codecs & ALSA Architecture (Triple-SSI)

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `EP085_Main_R` / kernel static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` & `--dsi-probe v2` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

The Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) features a Triple-SSI digital audio routing architecture built on the NXP `i.MX6Quad` (`IC2000 MCIMX6Q5EYM10AD`) Synchronous Serial Interface (`SSI`) and `AUDMUX` blocks, driving five AKM converter ICs across `DWX3864` (`MAIN ASSY`) and `DWX3865` (`IO ASSY`).

---

## 1. Master Audio Clocking, `IC3502 CY2302SXI-1` & `debugfs` Clock Tree

The entire digital audio subsystem is clocked synchronously from a dedicated low-jitter oscillator and clock multiplier domain `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`:

- **Dedicated Clock LDO (`IC3500 NJM2831F33`):** `3.3 V` linear regulator on `DWX3864` (`MAIN ASSY`) generating `V+3R3D_CLK` exclusively for the audio clock domain, enabled by **`GPIO7_IO12` (`CLK_CONT`, ball `R1`)** during startup stage `Ton5` (`3.7 s` after `IMX_xRST`) `[OBSERVED-SCHEMATIC]`.
- **Clock Multiplier (`IC3502 CY2302SXI-1`):** Cypress zero-delay multiplier converting **`22.5792 MHz` $\rightarrow$ `45.1584 MHz` (`MCK`)**, feeding `i.MX6Q` pin `D7` (`CLK1_P` / `anaclk_1`) `[OBSERVED-SCHEMATIC]`.
- **Master Audio Clock (`anaclk_1` / `pll4_audio_main_clk`):** Exactly **`22,579,200 Hz`** (`512 × 44,100 Hz`), locked at a fixed **`44,100 Hz`** sample rate across `SSI1`, `SSI2`, and `SSI3` `[OBSERVED-HW-LIVE]`.

```mermaid
flowchart TD
    subgraph CLK["Dedicated Audio Clock Domain (DWX3864)"]
        LDO["IC3500 NJM2831F33 (3.3V V+3R3D_CLK, gated by GPIO7_IO12 CLK_CONT)"]
        CY["IC3502 CY2302SXI-1 (22.5792 -> 45.1584 MHz MCK)"]
        LDO --> CY
    end

    subgraph SOC["i.MX6Q AUDMUX & Triple-SSI Interfaces"]
        PLL4["anaclk_1 / pll4_audio_main_clk (22,579,200 Hz = 512 x 44.1 kHz)"]
        SSI1["imx-ssi.0 / ssi1_clk (AUD4 Master): hw:ak4458audio,0 (16ch S16_LE TDM256)"]
        SSI2["imx-ssi.1 / ssi2_clk (AUD5 Master): hw:ak4452audio,0 (2ch S24_LE I2S)"]
        SSI3["imx-ssi.2 / ssi3_clk (AUD6 Slave): hw:ak4452audio,1 (2ch S24_LE I2S)"]
    end

    subgraph CODECS["DWX3865 IO ASSY Converters (I2C0 0x10/0x12/0x13)"]
        AK4458["IC5400 AK4458VN (0-0010, 8ch DAC: Even Slots 12/14 Main, 8/10, 4/6, 0/2)"]
        AK4452_0["IC6600 AK4452AN/VN (0-0012, Phones DAC) + IC5203 AK5386VT (Input ADC, +16 dBu)"]
        AK4452_1["IC6000 AK4452VN (0-0013, DSF Send DAC) + IC6001 AK5386VT (DSF Return ADC)"]
    end

    CY -->|"CLK1_P (D7)"| PLL4
    PLL4 --> SSI1
    PLL4 --> SSI2
    PLL4 --> SSI3
    SSI2 -->|"Bit-Clock & Frame-Sync Master"| SSI3

    SSI1 -->|"ADAT_OUTPUT 16-Slot TDM256"| AK4458
    SSI2 <-->|"ADAT_HP / ADAT_INPUT"| AK4452_0
    SSI3 <-->|"ADAT_DSF_SND / ADAT_DSF_RTN"| AK4452_1
```

### Live `debugfs` Clock Tree (`16` Nodes Measured on Hardware)

Inspecting `/sys/kernel/debug/clock/` on stock `Linux 3.0.101-2790-gc248ed7` confirms the full `16`-node clock tree `[OBSERVED-HW-LIVE]`:

| # | Clock Node (`debugfs`) | Parent | `useCount` | Frequency (`Hz`) | Subsystem Role |
| :-: | :--- | :--- | :---: | :---: | :--- |
| `1` | `osc_clk` | `root` | `6` | `24,000,000` | Primary SoC `24 MHz` crystal oscillator |
| `2` | `cpu_clk` | `pll1_sw_clk` | `1` | `996,000,000` | Quad Cortex-A9 CPU clock (`performance`) |
| `3` | `anaclk_1` | `root` | `1` | `22,579,200` | External `IC3502 CY2302SXI-1` audio clock input |
| `4` | `pll4_audio_main_clk` | `anaclk_1` | `6` | `22,579,200` | Audio PLL master distribution node |
| `5` | `ssi1_clk` | `pll4_audio_main_clk` | `1` | `22,579,200` | `SSI1` (`AUD4` / `AK4458VN`) |
| `6` | `ssi2_clk` | `pll4_audio_main_clk` | `1` | `22,579,200` | `SSI2` (`AUD5` / `AK4452` + `IC5203`) |
| `7` | `ssi3_clk` | `pll4_audio_main_clk` | `1` | `22,579,200` | `SSI3` (`AUD6` / `AK4452` + `IC6001`) |
| `8` | `pll2_528_bus_main_clk` | `osc_clk` | `2` | `528,000,000` | System bus PLL (`528 MHz`) |
| `9` | `mmdc_ch0_axi_clk` | `periph_clk` | `8` | `528,000,000` | Dual-chip 32-bit DDR3 controller (`IC2300/2301`) |
| `10` | `axi_clk` | `periph_clk` | `2` | `264,000,000` | AXI interconnect clock |
| `11` | `ahb_clk` | `periph_clk` | `5` | `132,000,000` | AHB peripheral bus (`ipg_clk = 66 MHz`) |
| `12` | `sdma_clk` | `ahb_clk` | `5` | `132,000,000` | Smart DMA engine (ALSA & SPI DMA) |
| `13` | `usdhc3_clk` | `pll2_pfd_400M` | `1` | `198,000,000` | `uSDHC3` 8-bit internal `8 GB` eMMC (`IC3800`) |
| `14` | `ipu1_pixel_clk_0` | `ipu1_di_clk_0` | `1` | `33,000,000` | `IPUv3` LCD pixel clock (`pll5_video_main_clk = 231 MHz`) |
| `15` | `uart_clk` | `pll3_80M` | `2` | `80,000,000` | `UART1` debug & `UART2` DIN MIDI (`31,250 baud`) |
| `16` | `ecspi0_clk` | `pll3_60M` | `0` | `60,000,000` | `ECSPI1..5` base clock (`panel`/`CDC`/`DAC7811`) |

*(Additionally observed in `debugfs`: `enet_clk = 50 MHz` (`useCount=2`, `LAN8720A-CP` RMII) and `pwm_clk_1 = 22 MHz` (`useCount=1`, LCD backlight `PWM2_OUT`) `[OBSERVED-HW-LIVE]`.)*

---

## 2. Silicon Erratum `ERR-02`: `IC5203` & `IC6001` are `AK5386VT` (NOT `AK5358`)

In Pioneer's GPL kernel source tree, the two audio ADCs are misnamed as `AK5358`. Physical BOM and schematic verification in `QRT1001` (`p.9, p.10, p.20, p.21, p.46`) proves both devices are **AKM `AK5386VT`** 24-bit stereo ADCs `[OBSERVED-SCHEMATIC]`:
- **`IC5203 AK5386VT` (Input ADC):** Receives rear `INPUT L/R` (`JA5200/JA5201`) via three `NJM4580MD` op-amp stages (`IC5200 -> VR5200 -> IC5201 -> IC5202` with hardware limiter `LMT_CONT`), rated **`+16 dBu` max**, **`33 kOhm`** input impedance, transmitting I2S (`pin 9`) to `AUD5_RXD` (`ADAT_INPUT`, `hw:ak4452audio,0` `pcmC1D0c`) `[OBSERVED-SCHEMATIC]`.
- **`IC6001 AK5386VT` (DSF Return ADC):** Captures the Prophet-6 analog filter output after an attenuator stage (`ATT`), transmitting I2S (`pin 9`) to `AUD6_RXD` (`ADAT_DSF_RTN`, `hw:ak4452audio,1` `pcmC1D1c`) `[OBSERVED-SCHEMATIC]`.

---

## 3. Card 0: `IC5400 AK4458VN` 16-Channel TDM256 DAC (`hw:ak4458audio,0`)

- **Control & ALSA Node:** `I2C0` address **`0-0010`**, ALSA `hw:ak4458audio,0` (`/dev/snd/pcmC0D0p`), **Playback ONLY** `[OBSERVED-HW-LIVE]`.
- **Format & Frame Constraint (`ERR-03`, `QRT-ERR-09`):** Although `QRT1001 p.30` briefly describes `AUD4_TXD` as `8 SLOT TDM`, `ak4458.c:157` and live hardware probing verify **`16ch S16_LE TDM256 @ 44.1 kHz`**. Opening in 24-bit or 32-bit format or with 8 channels fails with `-EINVAL` `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
- **Verified Period Sweep (`period=512..32`):** Live `aplay`/`arecord` sweeps across `period=512` (`buffer=1536`), `256` (`768`), `128` (`384`), `64` (`192`), and `32` (`96`) all complete cleanly with **`rc=0`** (`aplayRc=0`, `arecordRc=0`) `[OBSERVED-HW-LIVE]`.
- **Heap Allocation Rule (`MUSL-TRAP-02`):** A 256-frame TDM256 period buffer occupies `256 × 16 × 2 = 8,192 B` (and larger ring buffers easily exceed `128 KiB`). Always allocate ALSA buffers on the heap or in `.bss` and set `pthread_attr_setstacksize >= 1 MiB` `[OBSERVED-HW-LIVE]`, `[DERIVED]`.

### TDM256 Even-Slot Allocation Map

Only **even-numbered slots** map to physical DAC channels on `IC5400 AK4458VN` (`NJM4580MD` differential-to-single-ended buffers `IC5401..IC5405` and output stages `IC5600..IC5604`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`:

| ALSA Channel Index | TDM256 Slot | Analog Hardware Routing (`DWX3865 IO ASSY`) |
| :---: | :---: | :--- |
| **`Channel 0 / 2`** | Slots `0 / 2` | **OUT 7 / OUT 8** (`IC5405 -> IC5604 -> JA5606/JA5607`) `[OBSERVED-HW-LIVE]` |
| **`Channel 4 / 6`** | Slots `4 / 6` | **OUT 5 / OUT 6** (`IC5402 -> IC5603 -> JA5604/JA5605`) `[OBSERVED-HW-LIVE]` |
| **`Channel 8 / 10`** | Slots `8 / 10` | **OUT 3 / OUT 4** (`IC5401 -> IC5602 -> JA5602/JA5603`) `[OBSERVED-HW-LIVE]` |
| **`Channel 12 / 14`** | **Slots `12 / 14`** | **MAIN / OUT 1–2 L/R** (`IC5403 -> IC5404/RY5400 -> IC5600 -> VR6800 MVR -> IC5601 -> JA5600/JA5601`) `[OBSERVED-HW-LIVE]` |
| `Odd Channels (1,3..15)` | Odd Slots | Inactive / Muted (`0`) `[OBSERVED-HW-LIVE]` |

> [!IMPORTANT]
> **MAIN OUT IS SLOTS 12 & 14:** Writing stereo audio to ALSA channels `0` and `1` produces **no audio on MAIN OUT (OUT 1–2)**. Route main stereo output exclusively to **Channel 12 (Left)** and **Channel 14 (Right)** `[OBSERVED-HW-LIVE]`.

---

## 4. Card 1, Device 0: `IC6600 AK4452AN/VN` + `IC5203 AK5386VT` (`hw:ak4452audio,0`)

- **Control & ALSA Node:** `I2C0` address **`0-0012`**, ALSA `hw:ak4452audio,0` (`pcmC1D0p` Headphone Out via `IC6603 NJM4580MD` + `IC6601/IC6602 NJM4556AD` $\rightarrow$ `JA6600 PHONES`, `100 + 100 mW @ 32 ohm`; `pcmC1D0c` Line Input via `IC5203 AK5386VT`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.
  *(Note `QRT-ERR-06`: `QRT1001 p.4/p.10` list `IC6600` as `AK4452VN`, while `p.46` lists `AK4452AN` `[OBSERVED-SCHEMATIC]`.)*
- **Format Requirement & `D3_AK4452_0_S24LE` Drift (`ERR-04`, `MUSL-TRAP-04`):**
  - The hardware accepts **`S16_LE`**, **`S24_LE`** (raw 24-bit), and **`S20_3LE`** `[OBSERVED-HW-LIVE]`.
  - Playing `S16_LE` to the headphone DAC causes bit-shift distortion; **`S24_LE` is required** for clean headphone playback `[OBSERVED-HW-LIVE]`.
  - **Measured Drift (`D3_AK4452_0_S24LE`):** Feeding a 32-bit `WAVE_FORMAT_EXTENSIBLE` WAV container (`S32_LE`) to stock `aplay` fails with **`rc=1` (`Sample format non available`)**. Always open the PCM device with explicit raw `S24_LE` (`-f S24_LE` or `SNDRV_PCM_IOCTL_HW_PARAMS`) `[OBSERVED-HW-LIVE]`.
- **`-6 dB` Headphone Digital Headroom:** Because `IC6601/IC6602` (`V+9HP`/`V-9HP`) have high analog gain, scale headphone digital samples by **`0.5f` (`-6.02 dB`)** before output to prevent analog clipping `[OBSERVED-HW-LIVE]`, `[DERIVED]`.
- **Clock Master (`SSI2`):** `hw:ak4452audio,0` supplies bit/frame clocks for `hw:ak4452audio,1` (`SSI3`) `[OBSERVED-HW-LIVE]`.

---

## 5. Card 1, Device 1: `IC6000 AK4452VN` + `IC6001 AK5386VT` (`hw:ak4452audio,1`)

- **Control & ALSA Node:** `I2C0` address **`0-0013`**, ALSA `hw:ak4452audio,1` (`pcmC1D1p` Prophet-6 DSF Send; `pcmC1D1c` DSF Return via `IC6001 AK5386VT`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.
- **Single-Process Unlinked Streaming Rule (`ERR-09`, `MUSL-TRAP-04`):**
  - Opening or closing `SSI1` (`pcmC1D0p` clock master) and `SSI2` (`pcmC1D1p/c` TX/RX) from separate processes triggers a kernel freeze inside **`imx-ssi.c:371-392` (`:384`)** and **`imx-ak4452.c:58-84`** `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
  - Never call `snd_pcm_link()`. Open `pcmC1D0p` first, then `pcmC1D1p` and `pcmC1D1c` unlinked (`O_NONBLOCK`) inside **one single process**, recovering buffer drift via `snd_pcm_forward()` `[OBSERVED-HW-LIVE]`.

---

## 6. ARM Cortex-A9 VFP Flush-To-Zero (FTZ) Mode

The Cortex-A9 VFPv3-D32 unit traps to slow software emulation on denormalized floats (common in IIR filter and reverb tails). Every real-time audio thread must enable Flush-To-Zero (`FZ`, bit 24) and Default NaN (`DN`, bit 25) in `FPSCR` `[OBSERVED-HW-LIVE]`:
- **Live Benchmark (`Megasonda D6`):** With `VFP FTZ` active (`FPSCR = 0x63000010`) and a `1 MiB` thread stack, single-core VFP throughput measures **`106.43 MFLOPS`** `[OBSERVED-HW-LIVE]`.

```c
#if defined(__ARM_ARCH_7A__) || defined(__arm__)
static inline void sp16_enable_vfp_flush_to_zero(void) {
    uint32_t fpscr;
    __asm__ volatile("vmrs %0, fpscr" : "=r"(fpscr));
    fpscr |= (1u << 24); /* Bit 24: Flush-to-zero (FZ) */
    fpscr |= (1u << 25); /* Bit 25: Default NaN mode (DN) */
    __asm__ volatile("vmsr fpscr, %0" : : "r"(fpscr));
}
#endif
```

---

## 7. Minimal Clean-Room C Code: 16-Channel TDM256 Output

```c
#include <alsa/asoundlib.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>

#define ALSA_DEVICE      "hw:ak4458audio,0"
#define SAMPLE_RATE      44100
#define CHANNELS         16
#define PERIOD_FRAMES    256

snd_pcm_t *sp16_open_main_dac(void) {
    snd_pcm_t *pcm_handle = NULL;
    snd_pcm_hw_params_t *hw_params = NULL;

    if (snd_pcm_open(&pcm_handle, ALSA_DEVICE, SND_PCM_STREAM_PLAYBACK, 0) < 0) {
        fprintf(stderr, "Failed to open %s\n", ALSA_DEVICE);
        return NULL;
    }

    snd_pcm_hw_params_alloca(&hw_params);
    snd_pcm_hw_params_any(pcm_handle, hw_params);
    snd_pcm_hw_params_set_access(pcm_handle, hw_params, SND_PCM_ACCESS_RW_INTERLEAVED);
    snd_pcm_hw_params_set_format(pcm_handle, hw_params, SND_PCM_FORMAT_S16_LE);
    snd_pcm_hw_params_set_channels(pcm_handle, hw_params, CHANNELS);

    unsigned int rate = SAMPLE_RATE;
    snd_pcm_hw_params_set_rate_near(pcm_handle, hw_params, &rate, 0);

    snd_pcm_uframes_t period_size = PERIOD_FRAMES;
    snd_pcm_hw_params_set_period_size_near(pcm_handle, hw_params, &period_size, 0);

    if (snd_pcm_hw_params(pcm_handle, hw_params) < 0) {
        fprintf(stderr, "Failed to apply HW parameters to %s\n", ALSA_DEVICE);
        snd_pcm_close(pcm_handle);
        return NULL;
    }

    return pcm_handle;
}

/* Interleave stereo audio into TDM256 Slots 12 and 14 (allocate dest_16ch on heap!) */
void sp16_interleave_main_stereo(int16_t *dest_16ch, const int16_t *left, const int16_t *right, size_t frames) {
    for (size_t f = 0; f < frames; ++f) {
        int16_t *frame_slot = &dest_16ch[f * 16];
        for (int ch = 0; ch < 16; ++ch) {
            frame_slot[ch] = 0;
        }
        frame_slot[12] = left[f];
        frame_slot[14] = right[f];
    }
}
```

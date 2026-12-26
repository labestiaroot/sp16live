# MIDI Subsystem Specification (DIN MIDI & USB-B Gadget)

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `EP085_Main_R` / kernel static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

The Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) implements two independent hardware MIDI transports on `DWX3864` (`MAIN ASSY`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`:
1. **5-Pin DIN MIDI (`IN / OUT / THRU`):** Isolated by **`IC3203 TLP2368`** on **`i.MX6Q UART2` (balls `R3`/`R5`)**, routed through **`IC3201`** (`GPIO1_IO05 MIDI_PASS`) and driven by `snd-din-midi.ko` + `midi_thru.ko`.
2. **USB-B Device Port:** Driven by an **Epson `IC4100 S2R72V27`** Hi-Speed USB Device controller (`16-bit EIM`, `IRQ 381`, kernel driver `s1r72v27`) with switchable gadget modules (`g_midi2.ko`, `g_mass_storage2.ko`, and unused `g_audio2.ko`).

---

## 1. Subsystem Architecture & `QRT1001 p.9` Erratum Correction (`ERR-08` / `QRT-ERR-01`)

> [!IMPORTANT]
> **Schematic Erratum Corrected (`QRT-ERR-01` / `ERR-08`):** The block diagram on `QRT1001 p.9` mislabels the DIN MIDI SoC peripheral as `UART3`, and early overlays misprinted the photocoupler as `TLP2366`. The `QRT1001 p.31` pin assignment table, `QRT1001 p.23` schematic, and live hardware prove DIN MIDI uses **`i.MX6Q UART2`** (balls **`R3` `UART2_TX_DATA`** and **`R5` `UART2_RX_DATA`**, base `0x021E8000`) and Toshiba **`IC3203 TLP2368`** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.

```mermaid
flowchart TD
    subgraph HARDWARE["DWX3864 MAIN ASSY Physical Connectors & Silicon"]
        DIN_IN["DIN 5-Pin IN (DKN1188)"] -->|"Opto-isolation"| OPTO["IC3203 Toshiba TLP2368"]
        OPTO -->|"MIDI_RXD -> Ball R5"| UART2_HW["i.MX6Q UART2 (0x021E8000 @ 31,250 baud, R3/R5)"]
        OPTO -->|"Direct THRU path"| MUX["IC3201 DIN_MIDI_THRU_GATE (GPIO1_IO05 Pin 5 MIDI_PASS)"]
        UART2_HW -->|"MIDI_TXD Ball R3"| MUX
        MUX --> DIN_OUT["DIN 5-Pin OUT / THRU (DKN1188)"]

        USBB_PORT["USB-B Port JA4100 (Rear Panel)"] <-->|"D+/D-"| EPSON["IC4100 Epson S2R72V27 (16-bit EIM, IRQ 381)"]
    end

    subgraph KERNEL["Linux Kernel Drivers (linux-3.0.101)"]
        SND_DIN["snd-din-midi.ko (17,964 B)<br/>ALSA hw:3,0 & /dev/din_midi"]
        MIDI_THRU["midi_thru.ko (5,612 B)<br/>/proc/midi_through"]
        G_MIDI["g_midi2.ko (22,184 B, card 2)<br/>or g_mass_storage2.ko (51,348 B)<br/>(g_audio2.ko 34,208 B unused)"]
    end

    subgraph USERSPACE["Userspace Layer"]
        RAW_DIN["ALSA RawMIDI: hw:3,0 (/dev/snd/midiC3D0)"]
        RT_QUEUE["Priority RT Queue: /dev/din_midi (ioctl 0x40047000)"]
        PROC_THRU["/proc/midi_through (echo 0/1)"]
        RAW_USB["ALSA RawMIDI: hw:2,0 (/dev/snd/midiC2D0)"]
    end

    UART2_HW <-->|"31,250 baud"| SND_DIN
    SND_DIN <--> RAW_DIN
    SND_DIN <--> RT_QUEUE
    MIDI_THRU -->|"IOMUXC 0x020E0240 + GPIO1_IO05"| MUX
    PROC_THRU --> MIDI_THRU
    EPSON <-->|"s1r72v27"| G_MIDI
    G_MIDI <--> RAW_USB
```

---

## 2. 5-Pin DIN MIDI Subsystem (`snd-din-midi.ko`)

- **SoC Controller:** `i.MX6Q UART2` (`mapbase = 0x021E8000`, `uart_clk = 80 MHz`) at exactly **`31,250 baud`** (`UBIR/UBMR` registers) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
- **Optical Isolation:** `IC3203` Toshiba **`TLP2368`** high-speed photocoupler (`Obs Point 68` pre-coupler, `Obs Point 69` post-coupler, `Obs Point 66` MIDI OUT) `[OBSERVED-SCHEMATIC]`. *(Note `QRT-ERR-04`: `QRT1001 p.4` and `p.8` swap `JA3200`/`JA3201` designations, both are `DKN1188` 5-pin DIN connectors `[OBSERVED-SCHEMATIC]`.)*
- **Warning on `/dev/ttymxc1`:** `/dev/ttymxc1` maps to the same `UART2` hardware for factory synchronization. During normal runtime, **never open `/dev/ttymxc1`**; use ALSA `hw:3,0` and `/dev/din_midi` `[OBSERVED-FW-STATIC]`.

### 2.1 Standard ALSA RawMIDI (`hw:3,0` / `/dev/snd/midiC3D0`)

Registers ALSA Card `3`, Device `0` (`snddinmidi` in `/proc/asound/cards`) for standard Note, Aftertouch, CC, Program Change, Pitch Bend, and SysEx traffic `[OBSERVED-HW-LIVE]`.

### 2.2 Low-Latency Priority Queue (`/dev/din_midi`)

- **Device Node:** `/dev/din_midi` (Major `155`, Minor `0`) `[OBSERVED-FW-STATIC]`.
- **IOCTL Command:** `DIN_MIDI_IOC_WD_SYS_RT_MES = 0x40047000` (`_IOW('p', 0, uint32_t)`), backed by a `1024`-entry priority queue ahead of the standard RawMIDI TX FIFO `[OBSERVED-FW-STATIC]`.
- **Mandatory Precondition (`-ESRCH`):** In `din-midi.c:820`, `if (!Substream) return -ESRCH;`. You **must open ALSA RawMIDI `hw:3,0` first** before issuing `ioctl()` calls on `/dev/din_midi` `[OBSERVED-FW-STATIC]`.

| `uint32_t req_message` | Transmitted Byte(s) | MIDI Real-Time / Common Meaning |
| :---: | :---: | :--- |
| `0` | `0xF8` | **Timing Clock** (`24` ppqn) `[OBSERVED-FW-STATIC]` |
| `1` | `0xFA` | **Start** `[OBSERVED-FW-STATIC]` |
| `2` | `0xFB` | **Continue** `[OBSERVED-FW-STATIC]` |
| `3` | `0xFC` | **Stop** `[OBSERVED-FW-STATIC]` |
| `4` | `0xFE` | **Active Sensing** `[OBSERVED-FW-STATIC]` |
| `5` | `0xFF` | **System Reset** `[OBSERVED-FW-STATIC]` |
| `(req & 0xFF) == 0xFF` | `0xF2, LSB, MSB` | **Song Position Pointer (SPP):** `(0xF2 << 24) \| (LSB << 16) \| (MSB << 8) \| 0xFF` `[OBSERVED-FW-STATIC]` |

---

## 3. Hardware MIDI THRU (`IC3201` + `midi_thru.ko`)

`IC3201` (`DIN_MIDI_THRU_GATE`) switches the DIN OUT connector between CPU `UART2_TX_DATA` (`R3`) and zero-latency hardware pass-through from `IC3203` (`MIDI_RXD`) `[OBSERVED-SCHEMATIC]`:
- **Control Interface:** `/proc/midi_through` (`midi_thru.ko`, `5,612 B`), manipulating `IOMUXC 0x020E0240` (`GPIO_7`) and `GPIO1_IO05` (`Pin 5`, `R4`, `MIDI_PASS`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`.

```sh
echo 1 > /proc/midi_through  # Hardware DIN IN -> DIN OUT THRU active
echo 0 > /proc/midi_through  # CPU UART2 / ALSA hw:3,0 drives DIN OUT
```

> [!CAUTION]
> **`H-05` Guard on Pin `5` (`GPIO1_IO05`):** Always toggle THRU via `/proc/midi_through`. Calling `read()` on pin `5` via `/dev/gpiodrv` triggers `gpiodrv.c:151-178` (`gpio_direction_input()`), leaving `IC3201` floating `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

---

## 4. USB-B Device Controller (`IC4100 S2R72V27`, `g_midi2.ko`, `g_mass_storage2.ko`, `g_audio2.ko`)

The rear USB-B port (`JA4100 DKN1237-A`) connects to an **Epson `IC4100 S2R72V27`** USB 2.0 Hi-Speed Device controller (`DWX3864`) `[OBSERVED-SCHEMATIC]`:
- **Host Bus & Driver:** **16-bit EIM bus** (`EIM_D0..15`, `A1..8`, `CS0`, `OE`, `RW`, `DTACK`), **`IRQ 381`** (`EIM_xINT` ball `R22`, `EIM_xDREQ` ball `R21`, `USBB_xRST` ball `N19` released at `Ton8` `8.2 s`), driven by built-in `epson_s1r72v27_udc` (`s1r72v27`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
- **Available USB Gadget Modules (`/lib/modules`):**
  - **`g_midi2.ko`** (`22,184 B`): Loaded by default in `usb_gadget.sh`; registers ALSA Card `2` (`hw:2,0`, `/dev/snd/midiC2D0`, `gmidi`, `VID 0x2B73`, `PID 0x0015`, `"PIONEER DJ TSP-16 MIDI"`, 1 IN / 1 OUT) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
  - **`g_mass_storage2.ko`** (`51,348 B`): Exposes internal eMMC (`IC3800` `/dev/mmcblk0`) to a host PC (used in stock Mass Storage mode and Test Mode `PAGE 9`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`.
  - **`g_audio2.ko`** (`34,208 B`): Compiled and shipped in `/lib/modules` as a Pioneer USB Audio Gadget module, **unused at stock runtime** `[OBSERVED-FW-STATIC]`.

```sh
/root/pdj/usb_gadget.sh midi probe          # Switch USB-B to g_midi2.ko (hw:2,0)
/root/pdj/usb_gadget.sh mass_storage probe  # Switch USB-B to g_mass_storage2.ko (/dev/mmcblk0)
```

---

## 5. Clean-Room C Snippet: Low-Latency Clock & SPP

```c
#include <fcntl.h>
#include <stdint.h>
#include <sys/ioctl.h>
#include <unistd.h>
#include <alsa/asoundlib.h>

#define DIN_MIDI_IOC_WD_SYS_RT_MES 0x40047000UL

typedef struct {
    snd_rawmidi_t *midi_out;
    int            din_fd;
} sp16_midi_handle_t;

int sp16_midi_open(sp16_midi_handle_t *handle) {
    /* Mandatory: open ALSA RawMIDI hw:3,0 before /dev/din_midi ioctls */
    if (snd_rawmidi_open(NULL, &handle->midi_out, "hw:3,0", SND_RAWMIDI_SYNC) < 0) {
        return -1;
    }
    handle->din_fd = open("/dev/din_midi", O_WRONLY | O_CLOEXEC);
    if (handle->din_fd < 0) {
        snd_rawmidi_close(handle->midi_out);
        return -2;
    }
    return 0;
}

int sp16_midi_send_clock(sp16_midi_handle_t *handle) {
    uint32_t cmd = 0u; /* 0xF8 Timing Clock */
    return ioctl(handle->din_fd, DIN_MIDI_IOC_WD_SYS_RT_MES, &cmd);
}

int sp16_midi_send_spp(sp16_midi_handle_t *handle, uint16_t midi_beats_16th) {
    uint8_t lsb = (uint8_t)(midi_beats_16th & 0x7Fu);
    uint8_t msb = (uint8_t)((midi_beats_16th >> 7) & 0x7Fu);
    uint32_t cmd = (0xF2u << 24) | ((uint32_t)lsb << 16) | ((uint32_t)msb << 8) | 0xFFu;
    return ioctl(handle->din_fd, DIN_MIDI_IOC_WD_SYS_RT_MES, &cmd);
}

void sp16_midi_close(sp16_midi_handle_t *handle) {
    if (handle->din_fd >= 0) close(handle->din_fd);
    if (handle->midi_out) snd_rawmidi_close(handle->midi_out);
}
```

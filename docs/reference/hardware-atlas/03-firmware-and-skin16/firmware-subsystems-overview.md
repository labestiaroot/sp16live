# Firmware Subsystems, Binaries, Threads & MCU Architecture (`v1.60` `Rev.6550`)

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = Ghidra `12.1.4` / Craft Anything static decompilation | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` `chrt` & runtime telemetry on physical hardware | `[DERIVED]` = Clean-room architectural synthesis.

This document catalogs the **`11` primary binaries** (9 ARM binaries + 2 Renesas M16C/65 sub-MCU firmwares) composing Pioneer DJ TORAIZ SP-16 firmware `v1.60` (`Rev.6550`), the internal C++ RTTI/DSP hierarchy including `unclassified_internal`, live `EP085_Main_R` thread scheduling (`32` `chrt` threads), and the exact `M2`/`M1` MCU functional split `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

---

## 1. Global Software Plane & `M2` / `M1` MCU Split

```mermaid
flowchart TD
    subgraph BOOT["Bootloader & Kernel"]
        UBOOT["u_boot_nand (ARM U-Boot 2009.08-svn, 666 funcs)"]
        KERNEL["Linux 3.0.101-2790-gc248ed7 (39,409 live kallsyms)"]
    end

    subgraph SATELLITES["System Daemons & Updater Utilities (8 ARM Satellites)"]
        TOOLS["iso_update (415) | check_sig (44) | mot2bin (33)<br/>appcon (43) | applog (31) | bl_test (40) | set_affinity_arm (33)"]
    end

    subgraph MAIN["Main Application"]
        EP085["EP085_Main_R (12,000,396 B, GCC Linaro 4.6.2)<br/>17,306 Ghidra / 24,380 Craft Anything funcs | 2,378 RTTI | 918 Vtables"]
    end

    subgraph MCUS["PADB ASSY DWX3869: Dual Renesas M16C/65 (R5F364AENFA-U0)"]
        M2["M2 uCOM IC8008 (PANELCOM2.mot SUB2 Rev.3671, 346 funcs)<br/>SPI 128B @ 3ms, CRC-16, 16 Pads, 3 Pots, DSX1128 Touch, 7 Encoders"]
        M1["M1 uCOM IC8005 (PANELCOM1.mot SUB1 Rev.5187, 479 funcs)<br/>RGB/Mono LEDs, DIM, Brightness, HardMute P7_5, POWER P1_7, FAULT_DET"]
    end

    UBOOT --> KERNEL
    KERNEL --> SATELLITES
    KERNEL --> EP085
    EP085 <-->|"ECSPI1 CS1 (/dev/subucom_spi0.1 128B @ 3ms)"| M2
    M2 <-->|"UART0 DMA0/1 (U0TB 0x025a / U0RB 0x025e)"| M1
```

### Toolchain, ABI & Corpus Totals `[OBSERVED-FW-STATIC]`

- **Compiler & ABI:** `GCC: (Freescale MAD -- Linaro 2011.07 -- Built at 2011/08/10 09:20) 4.6.2 20110630 (prerelease)`, 32-bit ARMv7-A ELF `softfp`, `/lib/ld-linux.so.3` (`<= GLIBC_2.13`), `20` shared libraries (including `libtcmalloc.so.4`, `libcld.so.0`, ICU `51`, `libasound.so.2`, `libX11`/`libXext`).
- **Decompiled Atlas Scale (`11` Binaries):** **`19,436` Ghidra functions** (`17,306` in `EP085_Main_R` + `2,130` across the other `10` binaries; `38,872` `.asm`/`.c` files `1:1`). Deep binary analysis (`Craft Anything`) detects **`24,380` functions**, **`168,270` basic blocks**, **`320,756` cross-references**, and **`15,048` strings** inside `EP085_Main_R`, with **`2,378` RTTI classes** and **`918` vtables**.

---

## 2. Complete Inventory of the `11` Binaries

| Binary ID | Target Path / Flash | Format / Arch | Size (B) | Ghidra Funcs | Core Role & Verified Split |
| :--- | :--- | :--- | :---: | :---: | :--- |
| **`EP085_Main_R`** | `/root/pdj/EP085_Main_R` | ELF32 ARMv7 `softfp` | `12,000,396` | `17,306` *(24,380 Deep)* | Main sampler, DSP (`HexaTrackAudioSystem`), sequencer, `skin16` GUI, panel SPI & Pro DJ Link `[OBSERVED-FW-STATIC]` |
| **`u_boot_nand`** | `/dev/mtd0` (`u-boot.bin.nand`) | RAW ARM U-Boot `2009.08` | `226,720` | `666` | Bootloader (`0x17800000`, `62 U_BOOT_CMD`, DDR plugin init) `[OBSERVED-FW-STATIC]` |
| **`panelcom1_mcu`** | `M1 uCOM (IC8005)` (`SUB1 Rev.5187`) | Renesas M16C/65 S2 | `96,734` | `479` | **LED matrix PWM (`TX[1..96]`, mono, DIM, Brightness), `HardMute P7_5`, `POWER P1_7`, `Standby ACK TX[103]`, `FAULT_DET`** `[OBSERVED-FW-STATIC]` |
| **`iso_update`** | `/mnt/iso/update` | ELF32 ARMv7 `softfp` | `162,583` | `415` | NAND/UBIFS + SPI sub-MCU flasher (`/dev/subucom_spi0.0`) `[OBSERVED-FW-STATIC]` |
| **`panelcom2_mcu`** | `M2 uCOM (IC8008)` (`SUB2 Rev.3671`) | Renesas M16C/65 S2 | `60,226` | `346` | **SPI `128 B @ 3 ms` concentrator (`CRCD`/`CRCIN`, `P8_2 XREADY2`), 16 FSR pads, 3 pots, `DSX1128` 4-wire touch, 7 encoders, `UART0 DMA0/1` bridge to `M1`** `[OBSERVED-FW-STATIC]` |
| **`check_sig`** | `/root/pdj/versionup/check_sig` | ELF32 ARMv7 `softfp` | `8,905` | `44` | `.UPD` `"LIVESAMPLER"` trailer & CRC32 validator `[OBSERVED-FW-STATIC]` |
| **`appcon`** | `/root/pdj/appcon` | ELF32 ARMv7 `softfp` | `7,539` | `43` | Interactive UDP console client (`127.0.0.1:20000` $\leftrightarrow$ `infra::DebugSub`) `[OBSERVED-FW-STATIC]` |
| **`bl_test`** | `/root/pdj/lcd_bl_test/bl_test` | ELF32 ARMv7 `softfp` | `7,379` | `40` | Factory LCD/backlight hardware test utility `[OBSERVED-FW-STATIC]` |
| **`mot2bin`** | `/mnt/iso/mot2bin` | ELF32 ARMv7 `softfp` | `7,421` | `33` | Motorola S-Record converter for `PANELCOM1/2.mot` `[OBSERVED-FW-STATIC]` |
| **`set_affinity_arm`** | `/root/pdj/thread_smp_affinity/` | ELF32 ARMv7 `softfp` | `6,501` | `33` | SMP core affinity controller `[OBSERVED-FW-STATIC]` |
| **`applog`** | `/root/pdj/applog` | ELF32 ARMv7 `softfp` | `6,436` | `31` | Timestamped UDP log collector (`0.0.0.0:20001`) `[OBSERVED-FW-STATIC]` |

---

## 3. `EP085_Main_R` Subsystems & `unclassified_internal` (`1,884` Functions)

In the deterministic `14`-subsystem Atlas taxonomy, `1,884` functions (`10.89%` of `17,306` Ghidra functions in `EP085_Main_R`) sit in `unclassified_internal` because they are invoked indirectly via `.init_array` or C++ virtual dispatch tables (`callers = 0`) `[OBSERVED-FW-STATIC]`:

1. **CRT Static Initializers (`394` `_INIT_*` + `entry` `0x000b5cc8` / `_FINI_0` `0x000b5d28`)** and **`1,417` `PURE_UNNAMED`** math/inline helpers `[OBSERVED-FW-STATIC]`.
2. **Polymorphic DSP & Filter Vtable Families (`~52` virtual slots):**
   - **`IirFilter` family (`0x0083bbb8`):** `IirLpf1stOrder`, `IirHpf1stOrder`, `IirLpf2ndOrder`, `IirHpf2ndOrder`, `IirBpf2ndOrder`, `IirOff` (freeing `5` biquad buffers `param_1[4..8]`) `[OBSERVED-FW-STATIC]`.
   - **`IirFilter2` parametric EQ family (`0x0083bc60`):** `HighShelvingFilter`, `LowShelvingFilter`, `PeakingFilter` (freeing `param_1[0x1f..0x23]`) `[OBSERVED-FW-STATIC]`.
   - **`SamplingRateAndBufferSizeVariable` (`0x0083ffc8`):** `DelayModule`, `DelayModuleStereo`, `SmoothingDelayModule`, `SignalGate`, `ReverbAllPassFilter`, `ReverbCombFilter` `[OBSERVED-FW-STATIC]`.
   - **Hardware/Control & Audio Buffers:** `DaveSmithManager` (`setSendTrackIndex`), `DaveSmithController` (button `0x0f`), `RibbonController` (`LS_L_664` `AD7147`), `RingBuffer` (`VectorSignedToFloat`), `ParallelAudioProcessingManager` `[OBSERVED-FW-STATIC]`.
3. **Diagnostic & Codec Utilities (`21` string-bearing functions):**
   - **FLAC (`bank_005b`):** Statically linked `libFLAC` `FLAC__bitreader` (`0x005b5a18`) and `FLAC__bitwriter` (`0x005b9bb0`) `[OBSERVED-FW-STATIC]`.
   - **AutoIP / DHCP / Ethernet (`bank_0051..0052`):** `autoip_recv_arp` (`AF_PACKET` `ETH_P_ARP`), `SIOCGIFADDR` / `SIOCGIFNETMASK` (`eth0` DHCP ioctls), `ETHTOOL_GLINK` (`0x8946` cmd `0xa`), `sys_ctrl_*` `[OBSERVED-FW-STATIC]`.
   - **SPI Helpers (`bank_0038`):** `bits_per_word` (`0x80027003`/`0x40027003`) and `rx_bytes` (`0x80047004`/`0x40047004`) ioctl wrappers `[OBSERVED-FW-STATIC]`.
   - **JUCE IPC (`bank_0069`):** `"__ipc_p_"` atomic barrier dispatch (`0x0069ec90`) `[OBSERVED-FW-STATIC]`.

---

## 4. Live Thread Scheduling Profile (`32` `chrt` Threads of `EP085_Main_R`)

Megasonda `D2` (`chrt.txt`, observed `PID 13942`) captures all **`32` threads** of `EP085_Main_R`: **`7` `SCHED_FIFO`**, **`19` `SCHED_RR`**, and **`6` `SCHED_OTHER`** `[OBSERVED-HW-LIVE]`:

| Policy | Priority | Count | Thread Names (`EP085_Main_R` `PID 13942`) | Operational Role |
| :--- | :---: | :---: | :--- | :--- |
| **`SCHED_FIFO`** | `99` | **`7`** | `UIThread`, `UIThreadTimer`, `Juce ALSA`, `2× ALSAInput`, `AudioWorkerSC3`, `AudioWorkerSC4` | Real-time ALSA TDM/I2S callbacks, multi-core DSP workers, and panel/UI RT loops `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `99` | `1` | `JuceMIDIInput` | Low-latency MIDI ingestion `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `79` | `1` | `AudioRenderer` | Offline / bounce audio rendering `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `74` | `2` | `UsbMountManager`, `UsbCautionMng` | USB hotplug & safe-eject supervision `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `69` | `1` | `Juce Timer` | General framework timers `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `50` | `4` | `2× ClientSocket`, `NetworkManager`, `UsbStorage` | Network & USB mass-storage orchestration `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `30` | `4` | `sample preview`, `3× UDP_server` | Browser auditioning & Pro DJ Link UDP (`50000–50002`) `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `20` | `1` | `thumb cache` | Waveform/asset thumbnail caching `[OBSERVED-HW-LIVE]` |
| **`SCHED_RR`** | `10` | `5` | `FlashWriter`, `Autoip`, `autoip_recv_arp`, `SampAdjDMgr`, `PowerManager` | Flash writes, AutoIP/ARP, sample pool, Standby supervisor `[OBSERVED-HW-LIVE]` |
| **`SCHED_OTHER`** | `0` | **`6`** | `EP085_Main_R`, `AudioSrcHelper0`, `ProjectManager`, `SharedThread1`, `AudioEditor`, `RenderAudioJob` | Non-RT main loop, project `.prj` I/O, sample editing `[OBSERVED-HW-LIVE]` |

*(Count check: `7` FIFO + `1 + 1 + 2 + 1 + 4 + 4 + 1 + 5 = 19` RR + `6` OTHER = **`32` threads** `[OBSERVED-HW-LIVE]`.)*

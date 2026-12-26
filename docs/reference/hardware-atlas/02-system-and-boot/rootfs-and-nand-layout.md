# Root Filesystem, SoC Storage, Networking & NAND Partition Layout

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `uImage` / `rootfs` / `fw_env.txt` static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

This document specifies the compute silicon, memory, storage (`256 MiB` SLC NAND + `8 GB` eMMC), `100Base-TX` Ethernet PHY, USB Host, kernel capabilities, and partition layout of the Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`).

---

## 1. Compute Silicon, ABI & Kernel Telemetry (`D1`, `D8`)

| Subsystem | Verified Hardware / OS Detail | Source / Evidence |
| :--- | :--- | :--- |
| **SoC (`IC2000`)** | NXP **`MCIMX6Q5EYM10AD`** (`i.MX6Quad`, 4× ARMv7-A Cortex-A9 `0xc09` @ **`996 MHz`**, governor `performance`; available `996 / 792 / 396 MHz`; `24 MHz` + `32.768 kHz` XTALs; `anatoptz = 39°C`) | `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **System RAM (`IC2300/IC2301`)** | 2× Samsung **`K4B4G1646D-BCMA`** (`4 Gb x16` DDR3 SDRAM, 32-bit `MMDC` bus `1 GiB @ 528 MHz`; **`1,016,612 kB`** visible in `/proc/meminfo`, `677,344 kB` free with stock running, `0` swap) | `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **Target ABI & Libc** | **`armel` (`softfp` VFPv3-D32 + NEONv1)**, dynamic linker `/lib/ld-linux.so.3`, **`<= GLIBC_2.13`** (`libstdc++.so.6.0.16`) | `[OBSERVED-FW-STATIC]` |
| **Kernel & Symbols** | `Linux 3.0.101-2790-gc248ed7 #4 SMP PREEMPT`; **`39,409`** live `/proc/kallsyms` lines (`39,295` in static `uImage`) | `[OBSERVED-HW-LIVE]` |
| **RTC (`rtc0`)** | `snvs_rtc` internal SoC RTC (**no backup battery**; cold-boot date `1970-01-01`) | `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **Ethernet PHY (`IC2602`, `ERR-05`)** | SMSC/Microchip **`LAN8720A-CP`** (**`100Base-TX` RMII ONLY — NOT Gigabit RGMII**), `PHYAD=1`, `MII 100 Mb/s Full`, `GPIO2_IO13 ENET_ETHER_INT`, `GPIO2_IO14 ENET_xRST`, configured at `${SP16_IP}` | `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **USB-A Host (`IC502`)** | TI **`TPS2557DRB`** current-limited switch (`5 V / 500 mA`, `USBPWR_EN` ball `V5`, `USBPWR_OC` `GPIO4_IO14` ball `T6`) $\rightarrow$ `JA7600 DKB1118-A` (`DWX3868 USBA ASSY`) | `[OBSERVED-SCHEMATIC]` |
| **Userland Base** | LTIB rootfs, `BusyBox 1.20.2` (lacks `sha256sum`; use `openssl dgst -sha256`), `Dropbear 0.52`, `Xfbdev :0` (`800×480` 16bpp) | `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]` |

### Kernel Capabilities & Hard Limits (`linux-3.0.101/.config`)

- **Disabled in stock kernel:** `CONFIG_KEXEC` (no kexec), `CONFIG_NAMESPACES` (no `unshare`/container namespaces), `CONFIG_CGROUPS`, `CONFIG_IPV6`, `CONFIG_DEVTMPFS` (relies on `tmpfs /dev` + `udevd`), `CONFIG_POSIX_MQUEUE`, `CONFIG_EXT4_FS_POSIX_ACL`. `[OBSERVED-FW-STATIC]`
- **Enabled in stock kernel:** `CONFIG_EPOLL=y`, `CONFIG_EVENTFD=y`, `CONFIG_TIMERFD=y`, `CONFIG_SIGNALFD=y`, `CONFIG_BLK_DEV_LOOP=y`, `CONFIG_BLK_DEV_CRYPTOLOOP=y`, `CONFIG_EXT4_FS=y`, `CONFIG_TMPFS=y`, `CONFIG_SQUASHFS=y` (`v4 gzip`), `CONFIG_UBIFS_FS=y`, `CONFIG_SND_RAWMIDI=y`, `CONFIG_WATCHDOG_NOWAYOUT=y`. `[OBSERVED-FW-STATIC]`

---

## 2. GPMI-NAND (`IC2601 MX30LF2G18AC-TI`) & Internal eMMC (`IC3800 THGBMHG6C1LBAWL`)

### 2.1 Internal `8 GB` eMMC (`IC3800`)

- **Silicon:** Toshiba **`THGBMHG6C1LBAWL`** (`008G30`, `15,269,888` sectors, **`7.3 GiB`** usable FAT32 at `/mnt/emmc`) on `uSDHC3` 8-bit (`usdhc3_clk = 198 MHz`, `eMMC_xRST` ball `D15`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`.
- **Live Read Throughput (`Megasonda D8`):** `25.5 MB/s` (`4 MiB` sequential RO), **`31.2 MB/s`** peak RO `[OBSERVED-HW-LIVE]`.

### 2.2 `256 MiB` SLC GPMI-NAND (`IC2601`) Partition Map (`mtd0..mtd15`)

The Macronix **`MX30LF2G18AC-TI`** (`256 MiB` SLC NAND, 8-bit GPMI) exposes **`16` MTD partitions** (`mtd0..mtd15`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`:

| Partition | Size | Label | Format | Contents & Functional Role |
| :--- | :---: | :--- | :---: | :--- |
| **`mtd0`** | `3 MiB` | `boot` | Raw binary | U-Boot `2009.08-svn` (`u-boot.bin.nand`, `226,720 B`) `[OBSERVED-FW-STATIC]` |
| **`mtd1`** | `1 MiB` | `reserve1` | Raw binary | Reserved bootloader block `[OBSERVED-FW-STATIC]` |
| **`mtd2`** | `1 MiB` | `env` | U-Boot Env | Persistent environment (`fw_printenv` / `fw_setenv`) `[OBSERVED-FW-STATIC]` |
| **`mtd3`** | `10 MiB` | `kernel_a` | `uImage` | Active kernel bank A (`4,732,596 B`) `[OBSERVED-FW-STATIC]` |
| **`mtd4`** | `10 MiB` | `kernel_b` | `uImage` | Backup kernel bank B `[OBSERVED-FW-STATIC]` |
| **`mtd5`** | **`32 MiB`** | **`rootfs`** | UBIFS/tar.gz | Root filesystem (`rootfs1..4.tar.gz`) `[OBSERVED-FW-STATIC]` |
| **`mtd6`** | **`20 MiB`** | **`pdj`** | UBIFS/tar.gz | `/root/pdj/` (`EP085_Main_R`, scripts, `pdj.tar.gz`) `[OBSERVED-FW-STATIC]` |
| **`mtd7`** | **`20 MiB`** | **`data`** | **UBIFS (RW)** | `/root/data/` (user settings, `touchcalibration`, pad calibration, factory MAC) `[OBSERVED-FW-STATIC]` |
| **`mtd8`** | `20 MiB` | `reserve2` | Raw binary | Backup GUI resources (`gui.tar.gz`) `[OBSERVED-FW-STATIC]` |
| **`mtd9`** | `3 MiB` | `data_raw` | Raw binary | Factory default `/root/data/` backup (`rapid_boot=off`) `[OBSERVED-FW-STATIC]` |
| **`mtd10`**| `10 MiB` | `reserve3` | Raw binary | Reserved recovery storage `[OBSERVED-FW-STATIC]` |
| **`mtd11`**| **`118 MiB`**| **`misc`** | **SquashFS v4** | `bin.sfs` (`6.8 MiB`), `lib.sfs` (`48.9 MiB`), `share.sfs` (`12.1 MiB`) `[OBSERVED-FW-STATIC]` |
| **`mtd12`**| `8 MiB` | `reserve4` | UBIFS | Crash dump target formatted by `DebugSub::launchGdbserver` on `SIGSEGV` `[OBSERVED-FW-STATIC]` |
| `mtd13..15`| — | `block_*` | Multi-block | Aggregated MTD regions (`mtd15` used by `pre_update.sh`) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]` |

---

## 3. Flash Quota Invariant & Anti-Brick Protection

In the stock updater (`iso_update`), fixed partition archive quotas leave zero headroom `[OBSERVED-FW-STATIC]`:
- **`rootfs2.tar.gz` (`mtd5`):** Strictly **`<= 2,422,834` bytes** (`100.0%` full in stock `v1.60`).
- **`pdj.tar.gz` (`mtd6`):** Strictly **`<= 4,561,658` bytes** (`100.0%` full in stock `v1.60`).

> [!CAUTION]
> **NEVER MODIFY NAND PARTITIONS DIRECTLY:** Exceeding either archive quota overflows the updater/boot routine and causes a hard brick. Always execute custom code via non-destructive USB booting (`autoexec.bin`) `[DERIVED]`.

---

## 4. Startup Sequence & The `10 MiB` `/tmp` Space Trap

```mermaid
flowchart TD
    UBOOT["1. U-Boot 2009.08 (mtd0: bootcmd_nand)"] --> KERN["2. Linux 3.0.101-2790-gc248ed7 (39,409 kallsyms)"]
    KERN --> INITTAB["3. BusyBox /etc/inittab -> /etc/rc.d/rcS"]
    INITTAB --> SVCS["4. rc.conf services: mount-proc-sys -> udev -> hostname -> depmod -> modules -> filesystems -> syslog -> fslgnome"]
    SVCS -->|"Parallel udev rule"| UDEV["12-usb-memory-auto-mount.rules -> decrypt_autoexec.sh"]
    SVCS --> FSL["5. fslgnome: dbus + hald + startx (Xfbdev :0)"]
    INITTAB --> RCL["6. /etc/rc.d/rc.local: eth0 (${SP16_IP} 100Base-TX) + /root/pdj/apl_start &"]
    RCL --> APL["7. /root/pdj/apl_start: UBIFS /root/data, MIDI .ko, PHY reset, EP085_Main_R"]
```

In `/etc/rc.d/rc.conf` (`RAMDIRS="/tmp /etc /var"`, `TMPFS_SIZE="10240k"`), `/etc/rc.d/init.d/filesystems` mounts a single **`10 MiB` `tmpfs`** at `/mnt/rwfs` and bind-mounts `/tmp`, `/etc`, and `/var` over it `[OBSERVED-FW-STATIC]`. Any custom workload must mount a dedicated `128 MiB` `tmpfs` (see [Zero-Flash USB Booting](./zero-flash-usb-booting.md)) `[DERIVED]`.

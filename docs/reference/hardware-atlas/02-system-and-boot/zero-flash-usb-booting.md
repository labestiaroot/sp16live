# Zero-Flash USB Booting Strategies (`autoexec.bin` & Hot-Plug Protocol)

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-FW-STATIC]` = `rcS` / `rc.conf` / `udev` / `decrypt_autoexec.sh` static analysis | `[OBSERVED-HW-LIVE]` = Physical USB execution telemetry | `[DERIVED]` = Clean-room operational workflow.

By leveraging the stock USB `autoexec.bin` mechanism, dedicated RAM disks (`tmpfs 128m`), and isolated chroot/overlay mounts, developers can run custom applications or modern Linux userlands on the Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) without touching internal GPMI-NAND flash (**Zero-Flash Invariant**).

---

## 1. The Stock USB `autoexec.bin` Mechanism (`udev` $\rightarrow$ `decrypt_autoexec.sh`)

When a FAT32 MBR USB drive is inserted on the top USB-A Host port (`JA7600`, `IC502 TPS2557DRB`), the stock `udev` subsystem triggers `[OBSERVED-FW-STATIC]`:
- **Rule File:** `/etc/udev/rules.d/12-usb-memory-auto-mount.rules`
- **Trigger Script:** `/root/pdj/decrypt_autoexec.sh`
- **Container Target:** `/media/usb1/sda1/autoexec.bin` (encrypted ISO9660 volume decrypted via `losetup -e aes` using the unit's internal key under `/usr/local/pdj/` — never stored on the USB stick per `INV-FW-03`).
- **Entrypoint:** Mounts the decrypted ISO9660 image at `/mnt/iso` and executes `/mnt/iso/autoexec.sh` as `root` `[OBSERVED-FW-STATIC]`.

```mermaid
flowchart TD
    USB["USB FAT32 MBR Inserted (Hot-Plug after Stock Boot)"] --> UDEV["12-usb-memory-auto-mount.rules"]
    UDEV --> SCRIPT["/root/pdj/decrypt_autoexec.sh"]
    SCRIPT --> DEC["losetup -e aes (Target Key in /usr/local/pdj/) -> /mnt/iso"]
    DEC --> RUN["Execute /mnt/iso/autoexec.sh as root"]
    RUN --> RAM["Mount Dedicated tmpfs 128m (Bypasses 10 MiB /tmp rwfs Trap)"]
    RAM --> CHOICE{"Clean-Room Execution Pattern"}
    CHOICE -->|"Option A: Native Boot Chooser"| APP["Direct Framebuffer (-fb) App Launcher + Dropbear :22"]
    CHOICE -->|"Option B: Loop Ext4 Chroot"| CHROOT["Loop-Mounted ext4 (Alpine musl / Debian) + /dev Whitelist"]
    CHOICE -->|"Option C: Bind Overlay"| BIND["mount -o bind /root/pdj + LD_PRELOAD Extension"]
    APP --> ROLL["Volatile RAM Only -> Clean Reboot to Stock NAND"]
    CHROOT --> ROLL
    BIND --> ROLL
```

---

## 2. Critical Boot-Order Invariant: Cold-Boot `udev` vs `filesystems` (`rwfs` Shadowing)

> [!IMPORTANT]
> **MANDATORY HOT-PLUG USB PROTOCOL:** Never insert an `autoexec.bin` USB drive during cold boot! Always boot the SP-16 cleanly into the stock system first, then insert the USB stick (**hot-plug**) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

Inspection of `/etc/rc.d/rcS` and `/etc/rc.d/rc.conf` reveals the exact startup service sequence `[OBSERVED-FW-STATIC]`:

```sh
cfg_services="mount-proc-sys  udev hostname  depmod modules filesystems syslog fslgnome"
```

1. **`udev` starts BEFORE `filesystems`:** If a USB stick is already plugged in at power-on (cold-boot), `udev` detects `1-1:*`, runs `decrypt_autoexec.sh`, and executes `/mnt/iso/autoexec.sh` **before** `/etc/rc.d/init.d/filesystems` runs `[OBSERVED-FW-STATIC]`.
2. **`filesystems` shadows `/tmp`, `/etc`, `/var`:** Immediately afterward, `filesystems` mounts a `10 MiB` `tmpfs` (`rwfs`) over `/mnt/rwfs` and bind-mounts `/tmp`, `/etc`, and `/var` on top of it, **completely hiding** any runtime directories, sockets, or launcher state created under `/tmp` during early cold-boot execution `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.
3. **Hot-Plug Guarantee:** Booting without the USB stick allows `filesystems` and `fslgnome` to finish mounting first; inserting the USB drive afterward ensures `/tmp` runtime paths and dedicated `tmpfs` mounts remain visible and stable `[OBSERVED-HW-LIVE]`.

---

## 3. Overcoming the `10 MiB` `/tmp` Trap (`tmpfs 128m`)

Because stock `/tmp`, `/etc`, and `/var` share a single `10 MiB` `tmpfs` (`TMPFS_SIZE="10240k"`), unpacking custom binaries or copying `EP085_Main_R` (`12,000,396 B`) into `/tmp` immediately fails with `No space left on device` `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

Because the SP-16 carries `1 GiB` of physical DDR3 (`1,016,612 kB` OS-visible), startup scripts should immediately allocate a dedicated **`128 MiB` `tmpfs`** (e.g., `/dev/sp16-ram` or `/tmp/sp16-ram` after `filesystems` has mounted) `[OBSERVED-HW-LIVE]`, `[DERIVED]`:

```sh
mkdir -p /dev/sp16-ram
mount -t tmpfs -o size=128m,nosuid,nodev tmpfs /dev/sp16-ram
```

---

## 4. Zero-Flash Execution Strategies Compared

| Strategy | Target Userland ABI | Mechanism | Key Constraints |
| :--- | :--- | :--- | :--- |
| **1. Native Binary / App Chooser** | `armel softfp <= GLIBC_2.13` or `-static` `musl` | Direct ELF execution from `autoexec.bin` / folder app | Must stop `EP085_Main_R` cleanly via `SIGTERM` (never `SIGSTOP`/`SIGABRT`/`SIGSEGV`) and reset `subucom_spi` timer (`WR_TIMER_ST=0`). `[OBSERVED-HW-LIVE]` |
| **2. Loop `ext4` Chroot** | Modern Alpine (`musl 1.2.5`) or Debian `armel` | `losetup` + `mount -t ext4` on USB image | Requires ALSA `time32` shim, `pthread` stack `>= 1 MiB`, and hermetic `/dev` whitelisting (never `mount --bind /dev`). `[OBSERVED-HW-LIVE]` |
| **3. Stock App Overlay** | Stock `EP085_Main_R` | `mount -o bind` on `/root/gui` + `LD_PRELOAD` | Preserves stock sequencer/audio; intercepts `LinuxComponentPeer` (`0x00ab5e10`) + `XPutImage` (not `XNextEvent`). `[OBSERVED-FW-STATIC]` |

---

## 5. Clean-Room Reference USB Startup Script (`autoexec.sh` Payload)

```sh
#!/bin/sh
set -e

USB_MOUNT="/media/usb1/sda1"
RAM_DIR="/dev/sp16-ram"

# 1. Allocate 128 MiB RAM disk (bypasses 10 MiB /tmp limit)
if ! grep -q "$RAM_DIR" /proc/mounts; then
    mkdir -p "$RAM_DIR"
    mount -t tmpfs -o size=128m,nosuid,nodev tmpfs "$RAM_DIR"
fi

# 2. Cleanly stop stock EP085_Main_R via SIGTERM (avoid DebugSub::launchGdbserver on SIGSEGV/SIGABRT)
if pidof EP085_Main_R > /dev/null; then
    killall -TERM EP085_Main_R || true
    sleep 1
    killall -KILL EP085_Main_R 2>/dev/null || true
fi

# 3. Optional: loop-mount an ext4 rootfs image with hermetic /dev whitelisting
if [ -f "$USB_MOUNT/sp16-rootfs.ext4" ]; then
    CHROOT_DIR="$RAM_DIR/chroot"
    mkdir -p "$CHROOT_DIR"

    LOOP_DEV=$(losetup -f)
    losetup "$LOOP_DEV" "$USB_MOUNT/sp16-rootfs.ext4"
    mount -t ext4 -o noatime,nodiratime "$LOOP_DEV" "$CHROOT_DIR"

    mount -t proc none "$CHROOT_DIR/proc"
    mount -t sysfs none "$CHROOT_DIR/sys"

    # Hermetic tmpfs /dev (NEVER bind host /dev to protect /dev/mtd* and /dev/mmcblk0*)
    mkdir -p "$CHROOT_DIR/dev"
    mount -t tmpfs -o nosuid,noexec,mode=0755 tmpfs "$CHROOT_DIR/dev"
    mknod -m 666 "$CHROOT_DIR/dev/null"           c 1 3
    mknod -m 666 "$CHROOT_DIR/dev/zero"           c 1 5
    mknod -m 666 "$CHROOT_DIR/dev/urandom"        c 1 9
    mknod -m 666 "$CHROOT_DIR/dev/fb0"            c 29 0
    mknod -m 666 "$CHROOT_DIR/dev/subucom_spi0.1" c 153 1
    mknod -m 666 "$CHROOT_DIR/dev/cdc_spi2.0"     c 152 0
    mknod -m 666 "$CHROOT_DIR/dev/dac_spi4.0"     c 150 0
    mknod -m 666 "$CHROOT_DIR/dev/gpiodrv"        c 248 0
    mknod -m 666 "$CHROOT_DIR/dev/din_midi"       c 155 0

    mkdir -p "$CHROOT_DIR/dev/snd"
    mount -o bind /dev/snd "$CHROOT_DIR/dev/snd"

    chroot "$CHROOT_DIR" /usr/bin/entrypoint.sh || true

    umount "$CHROOT_DIR/dev/snd" || true
    umount "$CHROOT_DIR/dev"     || true
    umount "$CHROOT_DIR/sys"     || true
    umount "$CHROOT_DIR/proc"    || true
    umount "$CHROOT_DIR"         || true
    losetup -d "$LOOP_DEV"       || true
fi
```

# Modern Userland Shims & `musl 1.2.5` ABI Traps on `Linux 3.0.101`

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-FW-STATIC]` = `linux-3.0.101/sound/asound.h` kernel audit | `[OBSERVED-HW-LIVE]` = Physical testbench & Megasonda `v4.0.0` verification | `[DERIVED]` = Clean-room shim implementation.

Running modern `musl 1.2.5` userland binaries (static `armhf`/`musl` executables or Alpine Linux chroots) on top of the Pioneer DJ TORAIZ SP-16's immutable **`Linux 3.0.101-2790-gc248ed7`** kernel exposes **four verified ABI traps (`MUSL-TRAP-01..04`)**, plus VFP denormal handling and hermetic `/dev` isolation `[OBSERVED-HW-LIVE]`.

---

## 1. The `4` Verified `musl 1.2.5` ABI Traps on `Linux 3.0.101`

| Trap ID | Failure Mode / Symptom | Root Cause on `Linux 3.0.101` | Verified Mitigation |
| :--- | :--- | :--- | :--- |
| **`MUSL-TRAP-01`** | `sched_setscheduler()` returns **`ENOSYS`** | `musl 1.2.5` routes `sched_setscheduler()` through a stub/wrapper incompatible with the legacy syscall surface on `3.0.101` `[OBSERVED-HW-LIVE]`. | Invoke **`syscall(SYS_sched_setscheduler, pid, policy, &param)`** directly (verified `errno=0`, `SCHED_FIFO` active on hardware) `[OBSERVED-HW-LIVE]`. |
| **`MUSL-TRAP-02`** | Immediate **`SIGSEGV` (`rc=139`)** in audio/SPI threads | `musl` defaults to a **`128 KiB`** thread stack (`PTHREAD_STACK_MIN = 2 KiB`), overflowing on 16-ch TDM or SPI buffers (`256 KiB` local arrays) `[OBSERVED-HW-LIVE]`. | Set **`pthread_attr_setstacksize >= 1 MiB` (`1,048,576 B`)** and allocate all PCM/TDM/SPI buffers on heap or in `.bss` `[OBSERVED-HW-LIVE]`. |
| **`MUSL-TRAP-03`** | ALSA ioctls fail with **`-ENOTTY`** / **`-EINVAL`** | `musl 1.2.5` uses 64-bit `time_t` (`sizeof(struct timespec) == 16`), while `Linux 3.0.101` encodes 32-bit `time_t` (`sizeof(struct timespec) == 8`) inside `_IOC_SIZE()` `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`. | Apply a **`time32` shim** for the `6` `sound/asound.h` structs OR restrict raw ioctls to non-`timespec` commands (`HW_PARAMS`, `SW_PARAMS`, `DELAY`, `PREPARE`, `START`, `DROP`, `FORWARD`, `WRITEI_FRAMES`, `READI_FRAMES`) `[OBSERVED-HW-LIVE]`. |
| **`MUSL-TRAP-04`** | `AK4452` WAV fails (`rc=1`) & `SSI2/SSI3` kernel freeze | `WAVE_FORMAT_EXTENSIBLE` 32-bit containers are rejected (`S32_LE` unavailable); `snd_pcm_link()` or multi-process open triggers `imx-ssi.c:384` deadlock `[OBSERVED-HW-LIVE]`. | Send raw `S24_LE` frames (`HW_PARAMS`) and manage `pcmC1D0p` (clock master) + `pcmC1D1p/c` **unlinked in one non-blocking process** `[OBSERVED-HW-LIVE]`. |

---

## 2. `MUSL-TRAP-03`: The `6` Affected ALSA `time32` Structures (`sound/asound.h`)

Auditing `linux-3.0.101/include/sound/asound.h` identifies **exactly 6 structures** containing `struct timespec` fields requiring `time32` $\leftrightarrow$ `time64` translation `[OBSERVED-FW-STATIC]`:

| # | Structure Name | `asound.h` Lines | `timespec` Fields | Translation in `libasound.so.2` Shim |
| :-: | :--- | :---: | :--- | :--- |
| **1** | `struct snd_pcm_status` | `400–412` | `trigger_tstamp`, `tstamp` | Intercept `SNDRV_PCM_IOCTL_STATUS` (`'A' 0x20`); call kernel with `snd_pcm_status32` and widen `tv_sec`/`tv_nsec` to 64-bit. |
| **2** | `struct snd_pcm_mmap_status` / `snd_pcm_sync_ptr` | `414–420`, `431–441` | `tstamp` (in `union s`) | Intercept `SNDRV_PCM_IOCTL_SYNC_PTR` (`'A' 0x23`); fall back from direct mmap status to `sync_ptr` and translate timestamps. |
| **3** | `struct snd_rawmidi_status` | `535–541` | `tstamp` | Intercept `SNDRV_RAWMIDI_IOCTL_STATUS` (`'W' 0x20`) and widen `tstamp`. |
| **4** | `struct snd_timer_status` | `648–655` | `tstamp` | Intercept `SNDRV_TIMER_IOCTL_STATUS` (`'T' 0x14`) and widen `tstamp`. |
| **5** | `struct snd_timer_tread` | `697–701` | `tstamp` | Intercept `read()` on `/dev/snd/timer` in `TREAD` mode (`16 B` `tread32` $\rightarrow$ `24 B` `tread64`). |
| **6** | `struct snd_ctl_elem_value` | `816–840` | `tstamp` + padding | Intercept `SNDRV_CTL_IOCTL_ELEM_READ` (`0x12`) / `WRITE` (`0x13`); use 8-byte `timespec32` and pad to 128 bytes. |

*(Note: `sound/asequencer.h` contains zero `timespec` structures; `/dev/snd/seq` uses fixed `uint32_t` timestamps and works unmodified `[OBSERVED-FW-STATIC]`.)*

### Drop-In `LD_PRELOAD` `time32` Shim (`SNDRV_PCM_IOCTL_STATUS`)

```c
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <sys/ioctl.h>
#include <sound/asound.h>

struct timespec32 {
    int32_t tv_sec;
    int32_t tv_nsec;
};

struct snd_pcm_status32 {
    int32_t           state;
    struct timespec32 trigger_tstamp;
    struct timespec32 tstamp;
    uint32_t          appl_ptr;
    uint32_t          hw_ptr;
    int32_t           delay;
    uint32_t          avail;
    uint32_t          avail_max;
    uint32_t          overrange;
    int32_t           suspended_state;
    uint32_t          reserved_alignment;
    struct timespec32 audio_tstamp;
    uint8_t           reserved[60];
};

#define SNDRV_PCM_IOCTL_STATUS32 _IOR('A', 0x20, struct snd_pcm_status32)

static int (*real_ioctl)(int fd, unsigned long request, void *arg) = NULL;

int ioctl(int fd, unsigned long request, void *arg) {
    if (!real_ioctl) real_ioctl = dlsym(RTLD_NEXT, "ioctl");

    if (request == SNDRV_PCM_IOCTL_STATUS) {
        struct snd_pcm_status *status64 = (struct snd_pcm_status *)arg;
        struct snd_pcm_status32 status32;
        int ret = real_ioctl(fd, SNDRV_PCM_IOCTL_STATUS32, &status32);
        if (ret == 0) {
            status64->state = status32.state;
            status64->trigger_tstamp.tv_sec  = status32.trigger_tstamp.tv_sec;
            status64->trigger_tstamp.tv_nsec = status32.trigger_tstamp.tv_nsec;
            status64->tstamp.tv_sec          = status32.tstamp.tv_sec;
            status64->tstamp.tv_nsec         = status32.tstamp.tv_nsec;
            status64->appl_ptr        = status32.appl_ptr;
            status64->hw_ptr          = status32.hw_ptr;
            status64->delay           = status32.delay;
            status64->avail           = status32.avail;
            status64->avail_max       = status32.avail_max;
            status64->overrange       = status32.overrange;
            status64->suspended_state = status32.suspended_state;
        }
        return ret;
    }
    return real_ioctl(fd, request, arg);
}
```

---

## 3. `MUSL-TRAP-01`, `MUSL-TRAP-02` & VFP FTZ (`FPSCR |= 1<<24`)

Combine direct `SYS_sched_setscheduler`, explicit `1 MiB` thread stacks, heap/BSS audio buffers, and Cortex-A9 VFP Flush-To-Zero (`FPSCR = 0x63000010`, `106.43 MFLOPS`) `[OBSERVED-HW-LIVE]`:

```c
#include <pthread.h>
#include <sched.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>

static inline void sp16_enable_vfp_ftz(void) {
#if defined(__ARM_ARCH_7A__) || defined(__arm__)
    uint32_t fpscr;
    __asm__ volatile("vmrs %0, fpscr" : "=r"(fpscr));
    fpscr |= (1u << 24) | (1u << 25); /* FZ (bit 24) + DN (bit 25) */
    __asm__ volatile("vmsr fpscr, %0" : : "r"(fpscr));
#endif
}

int sp16_set_realtime_fifo(int priority) {
    struct sched_param sp = { .sched_priority = priority };
    /* Bypass musl ENOSYS wrapper (MUSL-TRAP-01) */
    return (int)syscall(SYS_sched_setscheduler, 0, SCHED_FIFO, &sp);
}

int sp16_spawn_audio_thread(pthread_t *tid, void *(*fn)(void *), void *arg) {
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    /* Expand musl 128 KiB default stack to 1 MiB (MUSL-TRAP-02) */
    pthread_attr_setstacksize(&attr, 1024u * 1024u);
    int rc = pthread_create(tid, &attr, fn, arg);
    pthread_attr_destroy(&attr);
    return rc;
}
```

---

## 4. Hermetic `/dev` Whitelisting (NAND Immunity)

When launching a chroot container, **never** run `mount --bind /dev $CHROOT/dev`, which exposes `/dev/mtd*`, `/dev/ubi*`, and `/dev/mmcblk0*`. Populate a dedicated `tmpfs` `/dev` containing only verified safe nodes `[DERIVED]`:

```sh
CHROOT_DEV="/dev/sp16-ram/chroot/dev"
mkdir -p "$CHROOT_DEV"
mount -t tmpfs -o nosuid,noexec,mode=0755 tmpfs "$CHROOT_DEV"

mknod -m 666 "$CHROOT_DEV/null"    c 1 3
mknod -m 666 "$CHROOT_DEV/zero"    c 1 5
mknod -m 666 "$CHROOT_DEV/random"  c 1 8
mknod -m 666 "$CHROOT_DEV/urandom" c 1 9
mknod -m 666 "$CHROOT_DEV/tty"     c 5 0
mknod -m 620 "$CHROOT_DEV/console" c 5 1

mknod -m 666 "$CHROOT_DEV/fb0"            c 29 0
mknod -m 666 "$CHROOT_DEV/subucom_spi0.1" c 153 1
mknod -m 666 "$CHROOT_DEV/cdc_spi2.0"     c 152 0
mknod -m 666 "$CHROOT_DEV/dac_spi4.0"     c 150 0
mknod -m 666 "$CHROOT_DEV/gpiodrv"        c 248 0
mknod -m 666 "$CHROOT_DEV/din_midi"       c 155 0

mkdir -p "$CHROOT_DEV/snd"
mount -o bind /dev/snd "$CHROOT_DEV/snd"
```

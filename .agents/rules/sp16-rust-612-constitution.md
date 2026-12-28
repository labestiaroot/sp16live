---
description: "Hard Rust + C11 hardware survival, RT determinism, Separation of Duties, and clean-room rules for SP16:LIVE v3 crates and native code."
trigger: glob
globs: "crates/**/*.rs,native/**/*.c,native/**/*.h"
---

# SP16:LIVE v3 — Rust & Mainline 6.12 C11 Constitution

- **Acyclic Crate DAG & `unsafe` Containment:**
  - `sp16-core`, `sp16-seq`, `sp16-model`, `sp16-ui`, `sp16-render`, `sp16-app`, and `sp16-sim` MUST remain `#![forbid(unsafe_code)]`.
  - `sp16-core`, `sp16-hal-sys`, `sp16-dsp`, and `sp16-seq` MUST compile cleanly with `#![no_std]` and zero heap allocations.
  - Isolate `unsafe` strictly inside `sp16-hal-sys/src/ffi.rs`, `sp16-dsp/src/neon_ffi.rs`, and the bounded `sp16-audio` RT/CLAP/FFI boundary modules; `sp16-render` is safe Rust only in `src/gles2.rs` (zero `unsafe`).
- **RT Audio & Threading Discipline (`Core 3`):**
  - Spawn every RT/DSP thread exclusively through `spawn_rt_thread()`; direct `std::thread::spawn` / `pthread_create` in audio/DSP paths is prohibited. Keep file/socket I/O off Core 3 RT paths (persistence goes through `sp16-model` atomic writers only). `clippy.toml` currently sets only `msrv = "1.80.0"` and does not define `disallowed-methods`; thread/file discipline is enforced by review, tests, and the explicit lint gates below.
  - Set `FPSCR.FZ | FPSCR.DN` (`0x0300_0000` RMW) on every RT/DSP/CLAP thread and wrap CLAP `process()` in `KeepDenormalMode`.
  - Call `mlockall(MCL_CURRENT)` ONLY (`MCL_FUTURE` permanently forbidden, `ERR-12`).
  - Zero heap allocations, zero `Mutex`/`RwLock`/`Condvar`, zero logging, zero file/socket I/O, and `<= 7` syscalls/block on the Core 3 RT audio thread.
- **ARMv7 NEON NaN Safety (`native/sp16-neon`):**
  - ARMv7 NEON lacks `vmaxnm`/`vminnm`; ALWAYS scrub `NaN`, `Inf`, and subnormals (`0x7F80_0000` mask) before `vmaxq_f32`/`vminq_f32` at every CLAP, FX, DSF, decoder, and DAC bus boundary.
- **Hardware Survival (`Mainline 6.12 LTS`):**
  - `ZERO-FLASH`: NEVER open `/dev/mtd*`, `/dev/ubi*`, raw `/dev/mmcblk0*`, `/dev/subucom_spi0.0`, `/dev/ttymxc1`, `/dev/mem`, or `/dev/watchdog`.
  - `H-05` & `ERR-11`: NEVER touch `GPIO3_IO29` (pin `93`); open `GPIO_V2` lines by name and hold `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) at `0`.
  - Panel SPI: `LedLevel(0..=74)` (`TX[1..96]`), `DimLevel(1..=4)` (`TX[110]`), `TX[119]=0xAA`, CRC-16/X-25, primed `XREADY2` gate, `SPI_CS_WORD` PIO on Core 2 `SCHED_FIFO 90` with mandatory bounded sleep, `POWER` on `RX[5] bit 4`, `DSX1128` `RX[0x2C..0x2F]` `4`-sample debounce.
  - `DAC7811`: clamp `[4..=3276]`, `0x0085d450` LUT + `>= 50 ms` slew, `0x1000 | code` MSB-first wire word on `6.12` `spidev`; Prophet-6 `sendGain=0.5`, `returnGain=2.1672`, `180°` negate, signed ping corr (never `abs()`).
  - Triple-SSI ALSA (`RED-09`): open by card name (`hw:ak4458audio,0`, `hw:ak4452audio,0`, `hw:ak4452audio,1`), zero `snd_pcm_link()`, slave-first `Drop` teardown.
  - Backlight (`INV-MS-BL`): NEVER touch `/sys/class/backlight/backlight*`; use DT-verified `pwm-backlight` steps `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`.
- **Persistence, `MemoryBudget` & `INV-FW-03`:**
  - `.sixteen` CBOR v2 canonical files ONLY (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`, `samples/`, `plugins/`, `source/`; ban `rack-*.cbor`) via `6`-phase `B.commit` WAL with `pre-read recover()` before `carry_over()`.
  - Every `> 64 KiB` dynamic allocation MUST hold an atomic `MemoryBudget` `BudgetGuard` inside the `832 MiB` App ceiling (`448 MiB` `SamplePool`, `128 MiB` `CLAP`, `64 MiB` `Undo`, `64 MiB` `FX`, `64 MiB` `Import`, `32 MiB` `UI`, `32 MiB` `Core`).
  - Zero `unwrap()`/`expect()`/`panic!()`/`todo!()` in production crates; zero RFC 1918 IPs, host paths, `dm-crypt` keys, or deprecated legacy project names.

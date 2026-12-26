# SP-16 Hardware Atlas Reference (Clean-Room Bundle)

Self-contained clean-room (`INV-FW-03`) hardware protocol, schematics, test-mode, Megasonda live telemetry, and legacy stock-subsystem reference for **Antigravity Cloud Remote Agents** working on `labestiaroot/sp16live` without local PC MCP access.

> **Linux `6.12 LTS` Delta Notice:** Some historical notes in this bundle (`rootfs-and-nand-layout.md`, `zero-flash-usb-booting.md`, `modern-userland-shims.md`, `power-and-standby-fix.md`) document the legacy stock `3.0.101` kernel environment from which hardware protocols were reverse-engineered. For **`labestiaroot/sp16live`**, ALWAYS enforce the reconciled **`newkernel` `6.12 LTS`** bindings (`GPIO_V2`, `spidev` `SPI_CS_WORD` + `XREADY2`, `etnaviv`/`kmsro`, ALSA card names, `BOOT-CONTRACT v0.2`) specified in [`SP16-HARDWARE-TRUTH-612.md`](../../00-inception/SP16-HARDWARE-TRUTH-612.md) and [`linux-612-ecosystem.md`](../linux-612-ecosystem.md).

---

## Hardware Protocols (`01-hardware-protocols/`)

- [`audio-codecs-alsa.md`](./01-hardware-protocols/audio-codecs-alsa.md) — `AK4458VN` + `AK4452VN` + `AK5388AEQ` Triple-SSI TDM256 topology, clocks (`45.1584 MHz` / `11.2896 MHz`), and ALSA ordering (`RED-09`).
- [`dave-smith-filter-spec.md`](./01-hardware-protocols/dave-smith-filter-spec.md) — Prophet-6 `SSI3` analog Send/Return (`sendGain=0.5`, `returnGain=2.1672`, `180°` inversion, `36`-sample lag), `DAC7811` CV control (`0x0085d450` LUT, `50 ms` slew), and `GPIO5_IO05` (`ERR-11`).
- [`gpio-map-and-warnings.md`](./01-hardware-protocols/gpio-map-and-warnings.md) — Reconciled GPIO pins, `H-05` lethal power-off trap (`GPIO3_IO29`), and `ERR-11` (`GPIO5_IO05` factory test mode).
- [`midi-subsystem-spec.md`](./01-hardware-protocols/midi-subsystem-spec.md) — DIN MIDI OUT/IN/THRU, USB-MIDI gadget (`f_midi`), and clock routing.
- [`subucom-spi-protocol.md`](./01-hardware-protocols/subucom-spi-protocol.md) — Front-panel MCU (`128`-byte TX/RX, CRC-16/X-25, `TX[1..96]` `0..=74`, `RX[5] bit 4` power button, `DSX1128` touch `RX[0x2C..0x2F]`, `Trap C` standby) and `AD7147` touch strip (`128`-step capacitive ring).
- [`touchscreen-and-display.md`](./01-hardware-protocols/touchscreen-and-display.md) — `800×480` LVDS0 timings (`33.3 MHz`), `pwm-backlight` calibrated brightness table, `INV-MS-BL`, and `DSX1128` affine calibration.

## System & Boot Context (`02-system-and-boot/`)

- [`modern-userland-shims.md`](./02-system-and-boot/modern-userland-shims.md) — ABI constraints (`armhf` Bookworm for Linux `6.12` vs legacy `armel` stock context), `FPSCR.FZ|DN`, and Vivante/`etnaviv` GPU notes.
- [`power-and-standby-fix.md`](./02-system-and-boot/power-and-standby-fix.md) — Clean standby sequence (`TX[102]=1`, `TX[103]=1`, `TX[119]=0xAA`, `Trap C`, `RED-09` ALSA teardown, FAT32 sync).
- [`rootfs-and-nand-layout.md`](./02-system-and-boot/rootfs-and-nand-layout.md) — Internal eMMC/SPI-NOR/partition anatomy (`ZERO-FLASH` prohibition reference).
- [`zero-flash-usb-booting.md`](./02-system-and-boot/zero-flash-usb-booting.md) — Zero-flash external USB boot invariants (superseded operationally by `BOOT-CONTRACT v0.2` on `newkernel` `6.12`).

## Legacy Firmware & UI Layout Reference (`03-firmware-and-skin16/`)

- [`firmware-subsystems-overview.md`](./03-firmware-and-skin16/firmware-subsystems-overview.md) — High-level hardware subsystem mapping observed on stock unit.
- [`skin16-gui-specification.md`](./03-firmware-and-skin16/skin16-gui-specification.md) — Canonical `800×480` SP-16 display grid, typography, meter, and widget geometry baseline.

## Schematics, Service & Live Telemetry (`04-schematics-service-and-diagnostics/`)

- [`factory-test-and-update-modes.md`](./04-schematics-service-and-diagnostics/factory-test-and-update-modes.md) — Hardware factory service modes, encoder/LED/strip verification patterns, and `ERR-11` isolation.
- [`live-hardware-megasonda-telemetry.md`](./04-schematics-service-and-diagnostics/live-hardware-megasonda-telemetry.md) — `45/46` empirical hardware probe measurements (`Megasonda`) confirming clocks, IRQs, audio latency, SPI timings, and thermal envelopes.
- [`pcb-bom-and-connectors-map.md`](./04-schematics-service-and-diagnostics/pcb-bom-and-connectors-map.md) — `QRT1001` `14` PCBs, `97` BOM silicon parts, and `20` `CN*` physical connectors.

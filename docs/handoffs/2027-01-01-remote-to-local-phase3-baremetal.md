# Handoff — Remote Cloud Agent → Local Bare-Metal Agent (Phase III)

> Filled instance of [`HANDOFF-TEMPLATE.md`](./HANDOFF-TEMPLATE.md).
> Filename follows `docs/handoffs/YYYY-MM-DD-<from>-to-<to>-<topic>.md`.

## 1. Header Metadata

- **Date:** 2027-01-01
- **Direction:** `Remote -> Local`
- **Active Phase:** Phase III — Bare-Metal HIL (`P0`→`P6`) on Pioneer DJ TORAIZ SP-16 (Linux 6.12 LTS)
- **Handoff author:** Remote Cloud Agent
- **Receiving agent:** Local Bare-Metal Agent
- **Repo SHAs:**
  - `sp16live`: `f12da92` (`main`) — `f12da926ced93e66c555e0f7530cda890cedabea`
  - `sp16-atlas`: `3e4c4a8` (Layer 3C sync, `PR #2`, `npm test` 6/6 PASS)
  - `PimpMySP16/newkernel`: `68b522f` (pinned `NEWKERNEL_REF`, 6.12 LTS)
  - `PimpMySP16/sp16-bootloader`: `v5` (`autoexec.bin`, `kernel/*.sha256`, `cmdline=sp16_dev=ssh,http sp16_dev_http_port=8080` in `apps/sp16live/app.ini`)

## 2. Current Verified State

- **CI:** 5/5 SUCCESS on `sp16live` `main @ f12da92`
- **Coverage:** LLVM `>= 93.00%` (floor gate held)
- **Safety gates:** `cargo clippy --workspace --all-targets -- -D warnings` PASS; `cargo audit` + `cargo deny check` PASS; `cargo-mutants` 100% on `sp16-core` / `sp16-seq` / `sp16-model`
- **Convergence:** 2/2 consecutive zero-defect waves (14/14 CLEAN), `0` open P0/P1/P2
- **Convergence detail:** C44 ALSA 6.12 XRUN prefill + `PREPARED` start hardening; C45 atomic `0o700` private-dir CLAP DSO staging; C46 ALSA 6.12 mmap XRUN recovery with `hw_ptr`-relative `appl_ptr`
- **Hardware/HIL:** emulator-only verified; bare-metal Phase III pending on physical hardware
- **RT tripwire:** `sp16-audio` + `sp16-dsp` `0` heap allocs on Core 3 RT ticks (`rt-audit`) PASS

## 3. Completed Since Last Handoff

- PRs: `#203` C44, `#204` C45, `#205` C46 (`native/sp16-hal-612/src/sp16_hal_hw_612.c`, `crates/sp16-audio/src/clap_abi.rs`)
- Fixes: ALSA 6.12 mmap XRUN recovery & prefill pointer desync; TOCTOU-free CLAP staging via atomic `0o700` dir + `O_NOFOLLOW | O_NONBLOCK`
- Telemetry runs: none bare-metal yet (Phase III to execute)

## 4. Evidence & Telemetry Attached

- Remote CI evidence: 5/5 SUCCESS, LLVM `>= 93.00%`, convergence waves C44–C46
- Bare-metal artifacts: pending — to be attached by Local Agent under `hil-reports/`
- Expected from Local Agent: `hil-reports/*.jsonl`, `hil-reports/*.md`, `dmesg` capture, `bootmenu-log.txt`, `.jsonl` summaries
- CI run: `sp16live` `main @ f12da92` (no host paths)

## 5. Open Findings / Bare-Metal Anomalies / Blockers

| ID | Severity | Summary | Repro steps | Affected files | Owner |
|---|---|---|---|---|---|
| — | — | None open (0 P0/P1/P2). Bare-metal findings to be appended by Local Agent. | — | — | — |

## 6. Next Immediate Actions (ordered checklist for receiving agent)

- [ ] 1. Clone `sp16live`, checkout `main`, verify `git rev-parse --short HEAD == f12da92`.
- [ ] 2. Prepare USB per [`LOCAL-AGENT-BAREMETAL-TESTING-GUIDE.md`](../guides/LOCAL-AGENT-BAREMETAL-TESTING-GUIDE.md) §1.2–§1.3 using `sp16live-baremetal-hil-ready-f12da92.zip`; verify `autoexec.bin`, `kernel/*.sha256`, `app.ini` (`kernel=6.12`, `cmdline=sp16_dev=ssh,http sp16_dev_http_port=8080`).
- [ ] 3. Stage SSH key at `<USB>/ssh/authorized_keys` (`0600`); never commit private keys.
- [ ] 4. Boot the SP-16 from USB (ZERO-FLASH); connect SSH to `${SP16_IP}` or link-local default.
- [ ] 5. Execute Phase III `P0`→`P6` via `--baremetal-suite` per the guide; collect `hil-reports/`, `dmesg`, `bootmenu-log.txt`.
- [ ] 6. Run `scripts/analyze-telemetry.py`; record grade (`H`/`EMU`/`S`), xruns, RT allocs, RSS vs `832 MiB`, SoC temp.
- [ ] 7. If all PASS: collect telemetry and open return handoff `YYYY-MM-DD-local-to-remote-phase3-baremetal.md`.
- [ ] 8. If any finding: append to §5 with severity P0/P1/P2, repro steps, affected files; do not touch flash.
- [ ] 9. Acknowledge and uphold Hardware Survival (§7) throughout.

## 7. Hardware Survival Ack

Receiving agent acknowledges and will uphold:

- `ZERO-FLASH` — no writes to flash / MMC / raw block devices; signal exit via `/run/sp16-next` (`menu` | `poweroff`)
- `H-05` — never read or toggle `GPIO3_IO29` (pin 93, `SABRESD_POWER_OFF`)
- `ERR-11` — `SEL_xDSF_THRU` (`GPIO5_IO05`, pin 133) held at `0`
- `INV-MS-BL` — only `/sys/class/backlight/pwm-backlight*/brightness` steps `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`
- `INV-MS-WDG` — `sp16-wdog` sole watchdog owner; never open `/dev/watchdog`
- `RED-09` — slave-first ALSA close; never `snd_pcm_link()` / re-rate `PLL4` (`45.1584 MHz`) / `alsactl restore`

---

**Roadmap after Phase III passes:** collect bare-metal telemetry → patch any real hardware findings → return handoff to Remote → proceed to **Phase IV (Visual Overhaul & Custom Assets/Icons screen-by-screen)** on top of the verified bare-metal foundation.

**Sign-off:** Remote Cloud Agent @ `f12da92` — 2027-01-01

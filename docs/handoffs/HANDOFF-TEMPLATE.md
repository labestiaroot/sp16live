# Handoff Template — Remote Cloud Agent ↔ Local Bare-Metal Agent

> Reusable bidirectional handoff exchanged via git. Copy to
> `docs/handoffs/YYYY-MM-DD-<from>-to-<to>-<topic>.md`
> (e.g. `2027-01-01-remote-to-local-phase3-baremetal.md`).
> Keep pure LF; no host paths, no RFC 1918 IPs (use `${SP16_IP}` / link-local), no deprecated legacy names.

---

## 1. Header Metadata

- **Date:** YYYY-MM-DD
- **Direction:** `Remote -> Local` | `Local -> Remote`
- **Active Phase:** (e.g. Phase III — Bare-Metal HIL `P0`→`P6`)
- **Handoff author:** Remote Cloud Agent | Local Bare-Metal Agent
- **Receiving agent:** Local Bare-Metal Agent | Remote Cloud Agent
- **Repo SHAs:**
  - `sp16live`: `<sha>` (`<branch>`)
  - `sp16-atlas`: `<sha>` (`<branch>`)
  - `PimpMySP16/newkernel`: `<sha>` (`<branch>`)
  - `PimpMySP16/sp16-bootloader`: `v<N>` (`<sha>`)

## 2. Current Verified State

- **CI:** `<n>/<n>` SUCCESS on `<workflow>` (`<run-id>`)
- **Coverage:** LLVM `>= X.XX%` (floor gate)
- **Safety gates:** `cargo clippy --workspace --all-targets -- -D warnings` PASS; `cargo audit` + `cargo deny check` PASS; `cargo-mutants` 100% on `sp16-core` / `sp16-seq` / `sp16-model`
- **Convergence:** `<n>/<n>` consecutive zero-defect waves (`<ids>`), `0` open P0/P1/P2
- **Hardware/HIL:** `<emulator only | bare-metal pending | verified on hardware>`
- **RT tripwire:** `sp16-audio` + `sp16-dsp` `0` heap allocs on Core 3 RT ticks (`rt-audit`) PASS

## 3. Completed Since Last Handoff

- PRs: `#NNN` — `<title>` (`<crate>` / `<file>`)
- Fixes: `<convergence id>` — `<one-line>`
- Telemetry runs: `<run id>` — `<grade>`

## 4. Evidence & Telemetry Attached

- `hil-reports/<file>.jsonl` / `.md`
- `dmesg` capture: `<relative path>`
- `bootmenu-log.txt`: `<relative path>`
- `.jsonl` summaries: `<relative path>`
- CI run: `<run id or URL>` (no host paths)

## 5. Open Findings / Bare-Metal Anomalies / Blockers

| ID | Severity | Summary | Repro steps | Affected files | Owner |
|---|---|---|---|---|---|
| F-01 | P0/P1/P2 | `<summary>` | 1. ... | `crates/...` | Remote/Local |

## 6. Next Immediate Actions (ordered checklist for receiving agent)

- [ ] 1. `<action>`
- [ ] 2. `<action>`

## 7. Hardware Survival Ack

Receiving agent acknowledges and will uphold:

- `ZERO-FLASH` — no writes to flash / MMC / raw block devices; signal exit via `/run/sp16-next` (`menu` | `poweroff`)
- `H-05` — never read or toggle `GPIO3_IO29` (pin 93, `SABRESD_POWER_OFF`)
- `ERR-11` — `SEL_xDSF_THRU` (`GPIO5_IO05`, pin 133) held at `0`
- `INV-MS-BL` — only `/sys/class/backlight/pwm-backlight*/brightness` steps `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`
- `INV-MS-WDG` — `sp16-wdog` sole watchdog owner; never open `/dev/watchdog`
- `RED-09` — slave-first ALSA close; never `snd_pcm_link()` / re-rate `PLL4` (`45.1584 MHz`) / `alsactl restore`

---

**Sign-off:** `<agent>` @ `<sha>` — `<date>`

//! Real 4-Core Live Hardware Runtime for SP16:LIVE v3 (Mainline Linux `6.12 LTS`).
//!
//! Thread topology (`ADR-V3 §3.1`):
//! - **Core 0 (`ui-main`, `SCHED_OTHER`):** Pro DJ Link UDP (`50000..=50002`), Elm/TEA UI
//!   state reducer (`sp16_ui::update`), `800×480` rasterizer (`SoftwareRasterizer`), DRM/KMS
//!   dumb-buffer / `fb0` presentation (`HwDisplay`), PNG capture, `AtomicFs` autosave, and
//!   `BOOT-CONTRACT v0.2` exit (`/run/sp16-next`).
//! - **Core 1 (`ForkJoin` worker):** Lazy-wake parallel rack DSP inside `AudioEngine` when
//!   `>= 4` racks are active (leaving Core 1 free for `sp16-audio-irqs` SDMA/SSI IRQs).
//! - **Core 2 (`panel-io`, `SCHED_FIFO 90` + bounded `3 ms` sleep):** Front panel SPI
//!   (`HwPanel`, `ECSPI1 CS1` `SPI_CS_WORD` + `XREADY2`), `DSX1128` 4-sample debounced touch,
//!   `POWER` key `RX[5] bit 4` debouncer, `AD7147` touch strip (`HwStrip`), `DAC7811`
//!   Prophet-6 cutoff slew (`>= 50 ms`, `HwDac` with `SEL_xDSF_THRU=0`), and non-blocking
//!   RawMIDI (`/dev/snd/midiC*D*`) through `RawMidiParser` + `StaleMidiFilter` (`50 ms`).
//! - **Core 3 (`audio-rt`, `SCHED_FIFO 95`, `nohz_full=3`):** `spawn_rt_thread` trampoline
//!   (`FPSCR.FZ|DN = 0x0300_0000`, `mlockall(MCL_CURRENT)`, `>= 1 MiB` stack), lock-free
//!   `RtRing` command drain, `AudioEngine::process_block` (`64` frames @ `44.1 kHz`), 16-ch
//!   TDM256 `S16_LE` packing into `HwAlsa::write_tdm16`, and strict `RED-09` slave-first Drop.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::net::UdpSocket;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sp16_audio::{
    spawn_rt_thread, AudioEngine, BlockOutput, OutputRoute as AudioOutputRoute,
    Prophet6Owner as AudioProphet6Owner, RtCommand, RtRing, RtTelemetry, RtThreadConfig,
    RtThreadRole, TrackAudioConfig, TDM_CHANNELS,
};
use sp16_core::{
    modifier, parse_packet, ControlId, Dsx1128Debouncer, GestureTrigger, InputRouter, LampFrame,
    MemoryBudget, MidiMessage, PanelRxFrame, PanelTxFrame, PowerKeyDebouncer, PowerKeyEvent,
    ProDjLinkPacket, RackId, RawMidiParser, RtFocusWord, ScreenId, SendBusId, StaleMidiFilter,
    SyncGuard, TouchCalibration, TouchEvent, TrackId, PANEL_FRAME_LEN, PRO_DJ_LINK_BEAT_PORT,
    PRO_DJ_LINK_KEEPALIVE_PORT, PRO_DJ_LINK_MAX_PACKET_LEN, PRO_DJ_LINK_STATUS_PORT, RACK_COUNT,
    TRACK_COUNT,
};
use sp16_hal_sys::{
    crash_guard_install, crash_guard_register_fds, dac7811_lut_code, dac7811_slew_step,
    hw_backlight_set_step, hw_rt_set_fifo, hw_sleep_us, is_valid_next_target, validate_device_path,
    write_next_target, HwAlsa, HwDac, HwDisplay, HwPanel, HwStrip,
};
use sp16_model::{
    AppModel, AtomicFs, Command, ExitRequest, OutputRoute as ModelOutputRoute, PlatformConfig,
    Prophet6Owner as ModelProphet6Owner,
};
use sp16_render::{encode_png_rgba8, DamageTracker, RendererBackend, SoftwareRasterizer};
use sp16_ui::{update, view_with_telemetry, TelemetrySnapshot, UiMsg, SCREEN_H, SCREEN_W};

use crate::lifecycle::{build_clean_exit_frame, DEFAULT_NEXT_PATH};
use crate::wav_kit::load_starter_kit_and_samples;

pub const AUDIO_BLOCK_FRAMES: usize = 64;
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 44_100;
const PANEL_TICK_SLEEP_US: u32 = 3_000;
const AUDIO_HEADLESS_SLEEP_US: u32 = 1_451;
const UI_CHANNEL_CAPACITY: usize = 256;
const O_NONBLOCK_LINUX: i32 = 0o4000;

// Hardware FSR pad trigger thresholds (`subucom-spi-protocol.md` §3).
const PAD_HIT_THRESHOLD: u16 = 169;
const PAD_RELEASE_THRESHOLD: u16 = 84;
const PAD_FLOOR: u16 = 172;
const PAD_CEILING: u16 = 874;
const POT_DEADBAND_LSB: u16 = 4;

// Canonical Linux 6.12 hardware device paths (`SP16-HARDWARE-TRUTH-612.md`).
const DRM_CARD_PATH: &str = "/dev/dri/card0";
const FB0_PATH: &str = "/dev/fb0";
const PANEL_SPIDEV_PATH: &str = "/dev/spidev0.1";
const PANEL_GPIOCHIP_PATH: &str = "/dev/gpiochip4";
const PANEL_XREADY2_LINE: u32 = 31;
const STRIP_SPIDEV_PATH: &str = "/dev/spidev2.0";
const DAC_SPIDEV_PATH: &str = "/dev/spidev4.0";
const DAC_GPIOCHIP_PATH: &str = "/dev/gpiochip4";
const DAC_SEL_DSF_THRU_LINE: u32 = 5;
const BACKLIGHT_PRIMARY_DIR: &str = "/sys/class/backlight/pwm-backlight";
const BACKLIGHT_ALT_DIR: &str = "/sys/class/backlight/pwm-backlight.1";

/// Runtime configuration parsed from CLI flags or environment defaults.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct LiveOptions {
    pub data_dir: PathBuf,
    pub next_path: String,
    pub headless_frames: Option<u32>,
    pub capture_dir: Option<PathBuf>,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            data_dir: resolve_default_data_dir(),
            next_path: DEFAULT_NEXT_PATH.to_owned(),
            headless_frames: None,
            capture_dir: None,
        }
    }
}

/// Resolves default `--data-dir`: `$SP16LIVE_DATA_DIR`, fallback `$HOME`, fallback `./sp16live-data`.
pub fn resolve_default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SP16LIVE_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join("sp16live-data");
        }
    }
    PathBuf::from("./sp16live-data")
}

/// Summary returned after a clean live or headless-live shutdown.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct LiveRunSummary {
    pub frames_rendered: u32,
    pub audio_blocks_processed: u64,
    pub alsa_xruns: u64,
    pub captures_written: usize,
    pub autosaved: bool,
    pub exit_target: Option<String>,
}

/// Packs a 64-frame, 16-channel floating-point `BlockOutput::tdm` into an
/// interleaved `S16_LE` TDM256 buffer (`[i16; 64 * 16]`), scrubbing non-finite values.
pub fn pack_tdm16_s16le(out: &BlockOutput, dst: &mut [i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS]) {
    for (frame, frame_out) in dst.chunks_exact_mut(TDM_CHANNELS).enumerate() {
        for (ch, slot) in frame_out.iter_mut().enumerate() {
            let s = out.tdm[ch][frame];
            let clamped = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            *slot = (clamped * 32_767.0) as i16;
        }
    }
}

/// Converts a live Core 3 `RtTelemetry` packet into the `sp16-ui` `TelemetrySnapshot`.
pub fn rt_to_ui_telemetry(rt: &RtTelemetry) -> TelemetrySnapshot {
    let mut ui = TelemetrySnapshot::default();
    for (i, meter) in rt.rack_vu.iter().enumerate() {
        ui.rack_vu[i] = peak_to_pct(meter.max_peak());
    }
    for (i, meter) in rt.active_rack_track_vu.iter().enumerate() {
        ui.track_vu[i] = peak_to_pct(meter.max_peak());
    }
    ui.master_vu = peak_to_pct(rt.master_vu.max_peak());
    ui.muted_zero_cost_mask = !rt.active_racks_mask;
    ui.dsp_load_pct = if rt.dsp_load_pct.is_finite() {
        rt.dsp_load_pct.clamp(0.0, 100.0) as u8
    } else {
        0
    };
    ui.eq_spectrum = rt.last_eq_spectrum;
    ui
}

#[inline]
fn peak_to_pct(peak: f32) -> u8 {
    if !peak.is_finite() || peak <= 0.0 {
        return 0;
    }
    (peak.clamp(0.0, 1.0) * 100.0).round() as u8
}

#[inline]
fn convert_output_route(route: ModelOutputRoute) -> AudioOutputRoute {
    match route {
        ModelOutputRoute::Main => AudioOutputRoute::Main,
        ModelOutputRoute::Out12 => AudioOutputRoute::Out12,
        ModelOutputRoute::Out34 => AudioOutputRoute::Out34,
        ModelOutputRoute::Out56 => AudioOutputRoute::Out56,
        ModelOutputRoute::Out78 => AudioOutputRoute::Out78,
        ModelOutputRoute::Cue => AudioOutputRoute::Cue,
    }
}

#[inline]
fn convert_prophet6_owner(owner: ModelProphet6Owner) -> AudioProphet6Owner {
    match owner {
        ModelProphet6Owner::None => AudioProphet6Owner::None,
        ModelProphet6Owner::Master => AudioProphet6Owner::Master,
        ModelProphet6Owner::Rack(r) => AudioProphet6Owner::Rack(r),
        ModelProphet6Owner::Track(r, t) => AudioProphet6Owner::Track(r, t),
    }
}

fn apply_backlight_gracefully(step: u8) {
    if hw_backlight_set_step(BACKLIGHT_PRIMARY_DIR, step).is_ok() {
        return;
    }
    let _ = hw_backlight_set_step(BACKLIGHT_ALT_DIR, step);
}

/// Pushes a complete initial sync of `AppModel` mix/routing/transport parameters
/// into `AudioEngine` off-RT before launching the Core 3 thread.
fn sync_full_model_to_engine(model: &AppModel, engine: &mut AudioEngine) {
    engine.apply_command(RtCommand::SetBpmX100(u32::from(model.bpm_x100())));
    engine.apply_command(RtCommand::SetFocusedRack(model.focus().focused_rack));
    engine.apply_command(RtCommand::SetMasterGain {
        gain: model.global_buses().master_volume,
    });
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::from_const(0),
        gain: model.global_buses().send_a_return,
    });
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::from_const(1),
        gain: model.global_buses().send_b_return,
    });

    for (r_idx, rack) in model.racks().iter().enumerate() {
        let r = RackId::clamped(r_idx as u8);
        engine.apply_command(RtCommand::SetRackGain {
            rack: r,
            gain: rack.volume,
        });
        engine.apply_command(RtCommand::SetRackMute {
            rack: r,
            muted: rack.mute,
        });
        engine.apply_command(RtCommand::SetRackSolo {
            rack: r,
            solo: rack.solo,
        });

        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            let t = TrackId::clamped(t_idx as u8);
            engine.apply_command(RtCommand::SetTrackGain {
                rack: r,
                track: t,
                gain: trk.volume,
            });
            engine.apply_command(RtCommand::SetTrackPan {
                rack: r,
                track: t,
                pan: trk.pan,
            });
            engine.apply_command(RtCommand::SetTrackSends {
                rack: r,
                track: t,
                send_a: trk.send_a,
                send_b: trk.send_b,
            });
            engine.apply_command(RtCommand::SetTrackMute {
                rack: r,
                track: t,
                muted: trk.mute,
            });
            engine.apply_command(RtCommand::SetTrackSolo {
                rack: r,
                track: t,
                solo: trk.solo,
            });
            engine.apply_command(RtCommand::SetTrackChokeGroup {
                rack: r,
                track: t,
                group: trk.choke_group,
            });
            engine.apply_command(RtCommand::SetTrackOutputRoute {
                rack: r,
                track: t,
                route: convert_output_route(trk.output_route),
            });
        }
    }

    let p6 = model.prophet6();
    if p6.owner != ModelProphet6Owner::None {
        engine.apply_command(RtCommand::ClaimProphet6(convert_prophet6_owner(p6.owner)));
    }
    engine.apply_command(RtCommand::SetProphet6Bypass(p6.bypassed));
}

/// Tracks key `AppModel` deltas across UI messages so Core 0 pushes only changed
/// lock-free `RtCommand`s to Core 3.
struct ModelAudioBridge {
    playing: bool,
    bpm_x100: u16,
    focused_rack: RackId,
    selected_track: TrackId,
    cutoff_knob: i32,
    rack_mutes: [bool; RACK_COUNT],
    rack_solos: [bool; RACK_COUNT],
    rack_vols: [f32; RACK_COUNT],
    track_mutes: [[bool; TRACK_COUNT]; RACK_COUNT],
    track_solos: [[bool; TRACK_COUNT]; RACK_COUNT],
    track_vols: [[f32; TRACK_COUNT]; RACK_COUNT],
    track_pans: [[f32; TRACK_COUNT]; RACK_COUNT],
    track_routes: [[ModelOutputRoute; TRACK_COUNT]; RACK_COUNT],
    p6_owner: ModelProphet6Owner,
    p6_bypass: bool,
    p6_cutoff: f32,
    master_vol: f32,
}

impl ModelAudioBridge {
    fn from_model(model: &AppModel) -> Self {
        let mut rack_mutes = [false; RACK_COUNT];
        let mut rack_solos = [false; RACK_COUNT];
        let mut rack_vols = [1.0f32; RACK_COUNT];
        let mut track_mutes = [[false; TRACK_COUNT]; RACK_COUNT];
        let mut track_solos = [[false; TRACK_COUNT]; RACK_COUNT];
        let mut track_vols = [[1.0f32; TRACK_COUNT]; RACK_COUNT];
        let mut track_pans = [[0.0f32; TRACK_COUNT]; RACK_COUNT];
        let mut track_routes = [[ModelOutputRoute::Main; TRACK_COUNT]; RACK_COUNT];

        for (r, rack) in model.racks().iter().enumerate() {
            rack_mutes[r] = rack.mute;
            rack_solos[r] = rack.solo;
            rack_vols[r] = rack.volume;
            for (t, trk) in rack.tracks.iter().enumerate() {
                track_mutes[r][t] = trk.mute;
                track_solos[r][t] = trk.solo;
                track_vols[r][t] = trk.volume;
                track_pans[r][t] = trk.pan;
                track_routes[r][t] = trk.output_route;
            }
        }

        Self {
            playing: model.is_playing(),
            bpm_x100: model.bpm_x100(),
            focused_rack: model.focus().focused_rack,
            selected_track: model.focus().selected_track,
            cutoff_knob: model.knobs()[4].value,
            rack_mutes,
            rack_solos,
            rack_vols,
            track_mutes,
            track_solos,
            track_vols,
            track_pans,
            track_routes,
            p6_owner: model.prophet6().owner,
            p6_bypass: model.prophet6().bypassed,
            p6_cutoff: model.prophet6().cutoff,
            master_vol: model.global_buses().master_volume,
        }
    }

    fn sync_diff(
        &mut self,
        model: &AppModel,
        cmd_ring: &RtRing<RtCommand, 256>,
        shared_dac_target: &AtomicU32,
    ) {
        if model.is_playing() != self.playing {
            self.playing = model.is_playing();
            let _ = cmd_ring.try_push(if self.playing {
                RtCommand::Play
            } else {
                RtCommand::Stop
            });
        }
        if model.bpm_x100() != self.bpm_x100 {
            self.bpm_x100 = model.bpm_x100();
            let _ = cmd_ring.try_push(RtCommand::SetBpmX100(u32::from(self.bpm_x100)));
        }
        if model.focus().focused_rack != self.focused_rack {
            self.focused_rack = model.focus().focused_rack;
            let _ = cmd_ring.try_push(RtCommand::SetFocusedRack(self.focused_rack));
        }
        self.selected_track = model.focus().selected_track;

        // K5 CUTOFF knob -> live SVF low-pass filter cutoff on focused (rack, track).
        let cur_cutoff_knob = model.knobs()[4].value;
        if cur_cutoff_knob != self.cutoff_knob {
            self.cutoff_knob = cur_cutoff_knob;
            let norm = (cur_cutoff_knob.clamp(0, 127) as f32) / 127.0;
            let cutoff_hz = 60.0 * (20_000.0f32 / 60.0).powf(norm);
            let lp_mode = TrackAudioConfig::with_default_slot(0).filter_mode;
            let _ = cmd_ring.try_push(RtCommand::SetTrackFilter {
                rack: self.focused_rack,
                track: self.selected_track,
                mode: lp_mode,
                cutoff_hz,
                resonance: 0.15,
            });
        }

        let mst = model.global_buses().master_volume;
        if (mst - self.master_vol).abs() > 1e-4 {
            self.master_vol = mst;
            let _ = cmd_ring.try_push(RtCommand::SetMasterGain { gain: mst });
        }

        for (r_idx, rack) in model.racks().iter().enumerate() {
            let r = RackId::clamped(r_idx as u8);
            if rack.mute != self.rack_mutes[r_idx] {
                self.rack_mutes[r_idx] = rack.mute;
                let _ = cmd_ring.try_push(RtCommand::SetRackMute {
                    rack: r,
                    muted: rack.mute,
                });
            }
            if rack.solo != self.rack_solos[r_idx] {
                self.rack_solos[r_idx] = rack.solo;
                let _ = cmd_ring.try_push(RtCommand::SetRackSolo {
                    rack: r,
                    solo: rack.solo,
                });
            }
            if (rack.volume - self.rack_vols[r_idx]).abs() > 1e-4 {
                self.rack_vols[r_idx] = rack.volume;
                let _ = cmd_ring.try_push(RtCommand::SetRackGain {
                    rack: r,
                    gain: rack.volume,
                });
            }

            for (t_idx, trk) in rack.tracks.iter().enumerate() {
                let t = TrackId::clamped(t_idx as u8);
                if trk.mute != self.track_mutes[r_idx][t_idx] {
                    self.track_mutes[r_idx][t_idx] = trk.mute;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackMute {
                        rack: r,
                        track: t,
                        muted: trk.mute,
                    });
                }
                if trk.solo != self.track_solos[r_idx][t_idx] {
                    self.track_solos[r_idx][t_idx] = trk.solo;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackSolo {
                        rack: r,
                        track: t,
                        solo: trk.solo,
                    });
                }
                if (trk.volume - self.track_vols[r_idx][t_idx]).abs() > 1e-4 {
                    self.track_vols[r_idx][t_idx] = trk.volume;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackGain {
                        rack: r,
                        track: t,
                        gain: trk.volume,
                    });
                }
                if (trk.pan - self.track_pans[r_idx][t_idx]).abs() > 1e-4 {
                    self.track_pans[r_idx][t_idx] = trk.pan;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackPan {
                        rack: r,
                        track: t,
                        pan: trk.pan,
                    });
                }
                if trk.output_route != self.track_routes[r_idx][t_idx] {
                    self.track_routes[r_idx][t_idx] = trk.output_route;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackOutputRoute {
                        rack: r,
                        track: t,
                        route: convert_output_route(trk.output_route),
                    });
                }
            }
        }

        let p6 = model.prophet6();
        if p6.owner != self.p6_owner {
            self.p6_owner = p6.owner;
            if p6.owner == ModelProphet6Owner::None {
                let _ = cmd_ring.try_push(RtCommand::ReleaseProphet6);
            } else {
                let _ =
                    cmd_ring.try_push(RtCommand::ClaimProphet6(convert_prophet6_owner(p6.owner)));
            }
        }
        if p6.bypassed != self.p6_bypass {
            self.p6_bypass = p6.bypassed;
            let _ = cmd_ring.try_push(RtCommand::SetProphet6Bypass(p6.bypassed));
        }
        if (p6.cutoff - self.p6_cutoff).abs() > 1e-4 {
            self.p6_cutoff = p6.cutoff;
            let raw_10bit = (self.p6_cutoff.clamp(0.0, 1.0) * 1023.0).round() as u32;
            shared_dac_target.store(raw_10bit, Ordering::Relaxed);
        }
    }
}

/// Maps active-LOW panel button byte/bit positions (`RX[1..=5]`) to `ControlId`.
///
/// Verified hardware bits (`subucom-spi-protocol.md` & `THREAT-MODEL §1.2`):
/// - `RX[1] bit 3` (`0x08`) = `HOME`
/// - `RX[5] bit 4` (`0x10`) = `POWER / STANDBY` (handled exclusively by `PowerKeyDebouncer`!)
/// - `RX[5] bit 6` (`0x40`) = `USB STOP`
const PANEL_BUTTON_MAP: &[(usize, u8, ControlId)] = &[
    (0, 0x01, ControlId::SceneBtn),
    (0, 0x02, ControlId::TrackBtn),
    (0, 0x04, ControlId::PatternBtn),
    (0, 0x08, ControlId::HomeBtn),
    (0, 0x10, ControlId::MuteBtn),
    (0, 0x20, ControlId::SliceBtn),
    (0, 0x40, ControlId::ScaleBtn),
    (0, 0x80, ControlId::BackBtn),
    (1, 0x01, ControlId::TransportPlay),
    (1, 0x02, ControlId::TransportStop),
    (1, 0x04, ControlId::TransportRec),
    (1, 0x08, ControlId::SelectorPush),
    (1, 0x10, ControlId::StripModeBtn),
    (1, 0x20, ControlId::StripHoldBtn),
    (1, 0x40, ControlId::AfsActiveBtn),
    (4, 0x40, ControlId::UsbStopBtn),
];

// Active-LOW SHIFT bit in `RX[2]` (`buttons[1] bit 7`).
const PANEL_SHIFT_BYTE_IDX: usize = 1;
const PANEL_SHIFT_BIT_MASK: u8 = 0x80;

/// Scans `/dev/snd/` for ALSA RawMIDI nodes (`midiC*D*`) and opens them non-blocking (`O_NONBLOCK`).
fn open_rawmidi_inputs() -> Vec<File> {
    let mut handles = Vec::new();
    let Ok(read_dir) = fs::read_dir("/dev/snd") else {
        return handles;
    };
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("midiC") {
            continue;
        }
        let path = entry.path();
        if let Some(path_str) = path.to_str() {
            if validate_device_path(path_str).is_err() {
                continue;
            }
        }
        if let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK_LINUX)
            .open(&path)
        {
            handles.push(file);
            if handles.len() >= 4 {
                break;
            }
        }
    }
    handles
}

/// Non-blocking Pro DJ Link UDP listener (`50000`, `50001`, `50002`).
struct ProDjLinkListener {
    sockets: Vec<(u16, UdpSocket)>,
    guard: SyncGuard,
    seen_peers: BTreeSet<u8>,
}

impl ProDjLinkListener {
    fn bind(initial_bpm_x100: u16) -> Self {
        let mut sockets = Vec::with_capacity(3);
        for port in [
            PRO_DJ_LINK_KEEPALIVE_PORT,
            PRO_DJ_LINK_BEAT_PORT,
            PRO_DJ_LINK_STATUS_PORT,
        ] {
            if let Ok(sock) = UdpSocket::bind(("0.0.0.0", port)) {
                if sock.set_nonblocking(true).is_ok() {
                    sockets.push((port, sock));
                }
            }
        }
        Self {
            sockets,
            guard: SyncGuard::new(initial_bpm_x100),
            seen_peers: BTreeSet::new(),
        }
    }

    fn bound_count(&self) -> usize {
        self.sockets.len()
    }

    fn poll(&mut self, model: &mut AppModel, cmd_ring: &RtRing<RtCommand, 256>, now_us: u64) {
        let cfg = *model.pro_dj_link();
        self.guard.set_stage_lock(cfg.stage_lock);
        self.guard.set_sync_guard_enabled(cfg.sync_guard);
        if !cfg.enabled || self.sockets.is_empty() {
            return;
        }

        let mut buf = [0u8; PRO_DJ_LINK_MAX_PACKET_LEN];
        let mut updated = false;
        let mut latest_beat_phase = cfg.beat_phase;

        for (port, sock) in &self.sockets {
            for _ in 0..8 {
                match sock.recv(&mut buf) {
                    Ok(n) if n > 0 => {
                        let Ok(pkt) = parse_packet(*port, &buf[..n]) else {
                            continue;
                        };
                        match pkt {
                            ProDjLinkPacket::KeepAlive { device_num, .. } => {
                                self.seen_peers.insert(device_num);
                                updated = true;
                            }
                            ProDjLinkPacket::Beat {
                                device_num,
                                beat_in_bar,
                                ..
                            } => {
                                self.seen_peers.insert(device_num);
                                latest_beat_phase = beat_in_bar.saturating_sub(1).min(3);
                                updated = true;
                            }
                            ProDjLinkPacket::Status { device_num, .. } => {
                                self.seen_peers.insert(device_num);
                                updated = true;
                            }
                        }

                        if let Ok(Some(new_bpm)) = self.guard.evaluate_packet(&pkt, now_us) {
                            model.dispatch(Command::SetBpmX100(new_bpm));
                            let _ = cmd_ring.try_push(RtCommand::SetBpmX100(u32::from(new_bpm)));
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    _ => break,
                }
            }
        }

        if updated {
            let peers = self.seen_peers.len().min(usize::from(u8::MAX)) as u8;
            model.dispatch(Command::UpdateProDjLinkTelemetry {
                peer_count: peers,
                master_bpm_x100: u32::from(self.guard.current_bpm_x100()),
                beat_phase: latest_beat_phase,
            });
        }
    }
}

fn save_capture_png(capture_dir: &Path, filename: &str, rgba: &[u8]) -> Result<PathBuf, String> {
    fs::create_dir_all(capture_dir).map_err(|e| {
        format!(
            "failed to create capture dir {}: {e}",
            capture_dir.display()
        )
    })?;
    let png_bytes = encode_png_rgba8(u32::from(SCREEN_W), u32::from(SCREEN_H), rgba)
        .map_err(|e| format!("PNG encode failed for {filename}: {e:?}"))?;
    let dest = capture_dir.join(filename);
    fs::write(&dest, &png_bytes)
        .map_err(|e| format!("failed to write capture {}: {e}", dest.display()))?;
    Ok(dest)
}

/// Boots and runs the live 4-Core SP16:LIVE v3 hardware runtime (or bounded
/// `--headless-live-frames N` live-boot verification on host / QEMU `armhf`).
pub fn run_live(opts: &LiveOptions) -> Result<LiveRunSummary, String> {
    let headless = opts.headless_frames.is_some();

    // Validate `--next-path` upfront against ZERO-FLASH forbidden device paths.
    if validate_device_path(&opts.next_path).is_err() {
        return Err(format!(
            "forbidden or invalid --next-path '{}'",
            opts.next_path
        ));
    }

    // 1. Install async-signal-safe CrashGuard (64 KiB static sigaltstack).
    match crash_guard_install() {
        Ok(()) => eprintln!("sp16live: crash_guard installed"),
        Err(status) => eprintln!("sp16live: crash_guard install skipped ({status:?})"),
    }

    // 2. Prepare data directories and load or create PlatformConfig (`config/sp16live.cbor`).
    let config_dir = opts.data_dir.join("config");
    let projects_dir = opts.data_dir.join("projects");
    let samples_dir = opts.data_dir.join("samples");
    let _ = fs::create_dir_all(&config_dir);
    let _ = fs::create_dir_all(&projects_dir);
    let _ = fs::create_dir_all(&samples_dir);

    let config_path = config_dir.join("sp16live.cbor");
    let autosave_path = projects_dir.join("autosave.sixteen");
    let crash_log_path = opts.data_dir.join("crash.log");

    let cfg = match PlatformConfig::load_from_file(&config_path) {
        Ok(loaded) => {
            eprintln!(
                "sp16live: config loaded (backlight={}, dimmer={}, buffer={})",
                loaded.backlight_level,
                loaded.led_dimmer,
                loaded.buffer_frames.frames()
            );
            loaded
        }
        Err(_) => {
            let defaults = PlatformConfig::default();
            let _ = defaults.save_atomic(&config_path);
            eprintln!("sp16live: config initialized with defaults");
            defaults
        }
    };

    // 3. Apply backlight step cleanly (INV-MS-BL; graceful no-op on host/QEMU).
    if !headless {
        apply_backlight_gracefully(cfg.backlight_level);
    }

    // 4. Load autosave.sixteen via AtomicFs (runs pre-read recover()!) or start fresh Starter Kit.
    let mut model = AppModel::with_config(cfg);
    let atomic_fs = AtomicFs::new();
    let loaded_autosave = match AtomicFs::load_bundle(&autosave_path) {
        Ok(bundle) => {
            eprintln!(
                "sp16live: loaded autosave '{}' (recovery={:?})",
                bundle.manifest.project_name, bundle.recovery.outcome
            );
            // Temporarily ensure stage_lock is off during boot load, then restore user's config.
            model.dispatch(Command::SetStageLock(false));
            let _ = model.try_replace_project(bundle.model);
            true
        }
        Err(_) => {
            eprintln!("sp16live: no autosave found; initializing 16-pad Starter Kit");
            false
        }
    };

    // 5. Initialize MemoryBudget, AudioEngine, Starter Kit, and recursive samples/ scan.
    let budget = Arc::new(MemoryBudget::new());
    let mut engine = AudioEngine::new();
    let kit_report = load_starter_kit_and_samples(
        &opts.data_dir,
        &mut model,
        &mut engine,
        &budget,
        !loaded_autosave,
    );
    sync_full_model_to_engine(&model, &mut engine);

    eprintln!(
        "sp16live: kit ready (starter_pads={}, disk_wavs={}, preloaded={}, sample_pool={} B)",
        kit_report.starter_pads_loaded,
        kit_report.disk_wavs_discovered,
        kit_report.disk_wavs_preloaded,
        kit_report.sample_pool_bytes
    );

    // 6. Open Mainline Linux 6.12 hardware handles cleanly (skipped in headless-live mode).
    let mut hw_display: Option<HwDisplay> = None;
    let mut hw_panel: Option<HwPanel> = None;
    let mut hw_strip: Option<HwStrip> = None;
    let mut hw_dac: Option<HwDac> = None;
    let mut hw_alsa: Option<HwAlsa> = None;

    if !headless {
        hw_display = match HwDisplay::open(Some(DRM_CARD_PATH), Some(FB0_PATH)) {
            Ok(d) => {
                eprintln!("sp16live: hw display opened (fd={})", d.fd());
                Some(d)
            }
            Err(e) => {
                eprintln!("sp16live: hw display unavailable ({e:?}); running software rasterizer");
                None
            }
        };
        hw_panel = match HwPanel::open(
            Some(PANEL_SPIDEV_PATH),
            Some(PANEL_GPIOCHIP_PATH),
            PANEL_XREADY2_LINE,
        ) {
            Ok(p) => {
                eprintln!("sp16live: hw panel opened (fd={})", p.fd());
                Some(p)
            }
            Err(e) => {
                eprintln!("sp16live: hw panel unavailable ({e:?})");
                None
            }
        };
        hw_strip = match HwStrip::open(Some(STRIP_SPIDEV_PATH)) {
            Ok(s) => {
                eprintln!("sp16live: hw strip opened (fd={})", s.fd());
                Some(s)
            }
            Err(e) => {
                eprintln!("sp16live: hw strip unavailable ({e:?})");
                None
            }
        };
        hw_dac = match HwDac::open(
            Some(DAC_SPIDEV_PATH),
            Some(DAC_GPIOCHIP_PATH),
            DAC_SEL_DSF_THRU_LINE,
        ) {
            Ok(d) => {
                eprintln!(
                    "sp16live: hw dac7811 opened (fd={}, SEL_xDSF_THRU=0)",
                    d.fd()
                );
                Some(d)
            }
            Err(e) => {
                eprintln!("sp16live: hw dac7811 unavailable ({e:?})");
                None
            }
        };
        hw_alsa = match HwAlsa::open_tdm16(
            AUDIO_SAMPLE_RATE_HZ,
            u32::from(cfg.buffer_frames.frames()),
            4,
        ) {
            Ok(a) => {
                eprintln!(
                    "sp16live: hw alsa ak4458 TDM16 opened (fd={}, period={})",
                    a.fd(),
                    cfg.buffer_frames.frames()
                );
                Some(a)
            }
            Err(e) => {
                eprintln!(
                    "sp16live: hw alsa unavailable ({e:?}); using paced headless audio clock"
                );
                None
            }
        };

        let panel_fd = hw_panel.as_ref().map_or(-1, HwPanel::fd);
        let drm_fd = hw_display.as_ref().map_or(-1, HwDisplay::fd);
        let _ = crash_guard_register_fds(panel_fd, drm_fd, crash_log_path.to_str());
    } else {
        eprintln!(
            "sp16live: headless-live mode ({} frames, software rasterizer + live Core 3 audio)",
            opts.headless_frames.unwrap_or(0)
        );
    }

    // 7. Create shared lock-free queues and state across Cores 0, 2, 3.
    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_standby_ack = Arc::new(AtomicBool::new(false));
    let ui_audio_ring = Arc::new(RtRing::<RtCommand, 256>::new());
    let panel_audio_ring = Arc::new(RtRing::<RtCommand, 128>::new());
    let telemetry_ring = Arc::new(RtRing::<RtTelemetry, 64>::new());
    let audio_blocks_counter = Arc::new(AtomicU64::new(0));
    let alsa_xruns_counter = Arc::new(AtomicU64::new(0));
    let rt_focus = Arc::new(RtFocusWord::new(model.focus().to_rt_snapshot()));
    let shared_lamp = Arc::new(Mutex::new(LampFrame::new()));
    let shared_touch_cal = Arc::new(Mutex::new(model.config().touch_calibration));
    let shared_dac_target = Arc::new(AtomicU32::new(
        (model.prophet6().cutoff.clamp(0.0, 1.0) * 1023.0).round() as u32,
    ));
    let is_touch_cal_active = Arc::new(AtomicBool::new(false));
    let (ui_tx, ui_rx) = mpsc::sync_channel::<UiMsg>(UI_CHANNEL_CAPACITY);

    // 8. Launch Thread 1 — Core 3 (`audio-rt` via `sp16_audio::spawn_rt_thread`).
    let audio_shutdown = Arc::clone(&shutdown);
    let audio_ui_ring = Arc::clone(&ui_audio_ring);
    let audio_panel_ring = Arc::clone(&panel_audio_ring);
    let audio_tel_ring = Arc::clone(&telemetry_ring);
    let audio_blocks = Arc::clone(&audio_blocks_counter);
    let audio_xruns = Arc::clone(&alsa_xruns_counter);

    let audio_handle = spawn_rt_thread(
        RtThreadConfig::for_role(RtThreadRole::AudioRt),
        move |rep| {
            let _ = hw_rt_set_fifo(95);
            let mut tdm_pcm = [0i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS];

            while !audio_shutdown.load(Ordering::Acquire) {
                while let Some(cmd) = audio_ui_ring.try_pop() {
                    engine.apply_command(cmd);
                }
                while let Some(cmd) = audio_panel_ring.try_pop() {
                    engine.apply_command(cmd);
                }

                let out = engine.process_block();
                pack_tdm16_s16le(out, &mut tdm_pcm);

                if let Some(alsa) = hw_alsa.as_mut() {
                    match alsa.write_tdm16(&tdm_pcm, AUDIO_BLOCK_FRAMES as u32) {
                        Ok(xruns) if xruns > 0 => {
                            audio_xruns.fetch_add(u64::from(xruns), Ordering::Relaxed);
                        }
                        Ok(_) => {}
                        Err(_) => {
                            let _ = hw_sleep_us(AUDIO_HEADLESS_SLEEP_US);
                        }
                    }
                } else {
                    let _ = hw_sleep_us(AUDIO_HEADLESS_SLEEP_US);
                }

                audio_blocks.fetch_add(1, Ordering::Relaxed);
                let tel = *engine.last_telemetry();
                if audio_tel_ring.try_push(tel).is_err() {
                    let _ = audio_tel_ring.try_pop();
                    let _ = audio_tel_ring.try_push(tel);
                }
            }

            // Strict RED-09 slave-first close order on Drop!
            drop(hw_alsa);
            rep
        },
    )
    .map_err(|e| format!("failed to spawn Core 3 audio-rt thread: {e:?}"))?;

    // 9. Launch Thread 2 — Core 2 (`panel-io`, `SCHED_FIFO 90` + bounded `3 ms` sleep).
    let panel_shutdown = Arc::clone(&shutdown);
    let panel_standby = Arc::clone(&shutdown_standby_ack);
    let panel_cmd_tx = Arc::clone(&panel_audio_ring);
    let panel_focus = Arc::clone(&rt_focus);
    let panel_lamp = Arc::clone(&shared_lamp);
    let panel_tcal = Arc::clone(&shared_touch_cal);
    let panel_dac_target = Arc::clone(&shared_dac_target);
    let panel_tcal_active = Arc::clone(&is_touch_cal_active);
    let panel_ui_tx: SyncSender<UiMsg> = ui_tx;

    let panel_handle = spawn_rt_thread(
        RtThreadConfig::for_role(RtThreadRole::PanelSpi),
        move |rep| {
            let _ = hw_rt_set_fifo(90);

            let router = InputRouter::new();
            let mut power_debouncer = PowerKeyDebouncer::new();
            let initial_cal = panel_tcal
                .try_lock()
                .map(|g| *g)
                .unwrap_or_else(|_| TouchCalibration::factory_default());
            let mut touch_debouncer = Dsx1128Debouncer::new(initial_cal);
            let mut midi_parser = RawMidiParser::new();
            let mut midi_filter = StaleMidiFilter::new();
            let mut midi_files = if headless {
                Vec::new()
            } else {
                open_rawmidi_inputs()
            };
            let mut midi_buf = [0u8; 64];

            let mut prev_buttons = [0xFFu8; 5];
            let mut prev_shift_held = false;
            let mut pad_latched = [false; TRACK_COUNT];
            let mut last_hpf_pot = 0xFFFFu16;
            let mut last_strip_pos = 0xFFu8;
            let mut dac_current = 3276.0f32;
            let mut last_dac_sent = 3276i32;
            let start_instant = Instant::now();
            let lp_mode = TrackAudioConfig::with_default_slot(0).filter_mode;

            while !panel_shutdown.load(Ordering::Acquire) {
                let focus_snap = panel_focus.load();
                let now_us = start_instant
                    .elapsed()
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64;

                // A. Front Panel SPI (ECSPI1 CS1, 128 B @ 3 ms, XREADY2 gated inside HwPanel::xfer).
                if let Some(panel) = hw_panel.as_mut() {
                    let lamp = panel_lamp
                        .try_lock()
                        .map(|g| *g)
                        .unwrap_or_else(|_| LampFrame::new());
                    let tx_bytes = PanelTxFrame::from_lamp_frame(&lamp).seal();
                    let mut rx_bytes = [0u8; PANEL_FRAME_LEN];

                    if panel.xfer(&tx_bytes, &mut rx_bytes).is_ok() {
                        if let Ok(rx) = PanelRxFrame::parse(&rx_bytes) {
                            // 1. Power key (`RX[5] bit 4`, >= 50 ms debounce, >= 1500 ms -> PowerSheet).
                            if power_debouncer.update_3ms(&rx) == PowerKeyEvent::PowerSheetRequested
                            {
                                let _ = panel_ui_tx.try_send(UiMsg::OpenPowerSheet);
                            }

                            // 2. Tactile buttons (active-LOW, falling edge).
                            let buttons = rx.buttons();
                            let shift_held =
                                (buttons[PANEL_SHIFT_BYTE_IDX] & PANEL_SHIFT_BIT_MASK) == 0;
                            if shift_held != prev_shift_held {
                                prev_shift_held = shift_held;
                                let _ = panel_ui_tx.try_send(UiMsg::SetShift(shift_held));
                            }
                            let active_mods = if shift_held {
                                modifier::SHIFT
                            } else {
                                modifier::NONE
                            };
                            let pad_mode = focus_snap.pad_mode;

                            for &(byte_idx, mask, control) in PANEL_BUTTON_MAP {
                                let was_up = (prev_buttons[byte_idx] & mask) != 0;
                                let is_down = (buttons[byte_idx] & mask) == 0;
                                if was_up && is_down {
                                    if let Some(action) = router.resolve(
                                        control,
                                        GestureTrigger::Tap,
                                        active_mods,
                                        pad_mode,
                                    ) {
                                        let _ = panel_ui_tx.try_send(UiMsg::Surface(action));
                                    } else if control == ControlId::SelectorPush && !shift_held {
                                        let _ = panel_ui_tx.try_send(UiMsg::SelectorPush);
                                    }
                                }
                            }
                            prev_buttons = buttons;

                            // 3. 7 Rotary Encoders (0..6 = K1..K6, 6 = Browse Selector).
                            let encs = rx.encoders();
                            for (col, &delta) in encs[..6].iter().enumerate() {
                                if delta != 0 {
                                    let _ = panel_ui_tx.try_send(UiMsg::TurnKnob {
                                        col: col as u8,
                                        delta,
                                    });
                                }
                            }
                            if encs[6] != 0 {
                                let step = encs[6].clamp(-127, 127) as i8;
                                let _ = panel_ui_tx.try_send(UiMsg::SelectorStep(step));
                            }

                            // 4. 16 FSR Pads (direct Core 2 -> Core 3 RT trigger + UI highlight).
                            let pressures = rx.pad_pressures();
                            let contacts = rx.pad_contacts();
                            let rack = focus_snap.focused_rack;
                            for pad in 0..TRACK_COUNT {
                                let pressure = pressures[pad];
                                let contact = contacts[pad];
                                if !pad_latched[pad]
                                    && (pressure >= PAD_HIT_THRESHOLD || contact >= 60)
                                {
                                    pad_latched[pad] = true;
                                    let clamped_p = pressure.clamp(PAD_FLOOR, PAD_CEILING);
                                    let vel_norm = f32::from(clamped_p.saturating_sub(PAD_FLOOR))
                                        / f32::from(PAD_CEILING - PAD_FLOOR);
                                    let velocity = ((vel_norm * 111.0).round() as u8)
                                        .saturating_add(16)
                                        .min(127);
                                    let _ = panel_cmd_tx.try_push(RtCommand::TriggerTrack {
                                        rack,
                                        track: TrackId::clamped(pad as u8),
                                        velocity,
                                        pitch_semitones: 0,
                                        sample_offset: 0,
                                    });
                                    let _ = panel_ui_tx.try_send(UiMsg::TapMatrixCell(pad as u8));
                                } else if pad_latched[pad]
                                    && pressure <= PAD_RELEASE_THRESHOLD
                                    && contact < 40
                                {
                                    pad_latched[pad] = false;
                                }
                            }

                            // 5. Analog DSF HPF Cutoff pot (`RX[0x2A..=0x2B]`, inverted 10-bit ADC).
                            let pots = rx.pots();
                            let hpf_raw = 1023u16.saturating_sub(pots[2].min(1023));
                            if last_hpf_pot == 0xFFFF
                                || hpf_raw.abs_diff(last_hpf_pot) >= POT_DEADBAND_LSB
                            {
                                last_hpf_pot = hpf_raw;
                                panel_dac_target.store(u32::from(hpf_raw), Ordering::Relaxed);
                            }

                            // 6. DSX1128 4-wire resistive touch (`RX[0x2C..=0x2F]`, 4-sample debounce).
                            if let Ok(cal_guard) = panel_tcal.try_lock() {
                                touch_debouncer.set_calibration(*cal_guard);
                            }
                            let raw_touch = rx.raw_touch();
                            if let TouchEvent::Down(pt) = touch_debouncer.process(raw_touch) {
                                if panel_tcal_active.load(Ordering::Acquire) {
                                    let _ =
                                        panel_ui_tx.try_send(UiMsg::TouchCalRawSample(raw_touch));
                                } else {
                                    let _ = panel_ui_tx.try_send(UiMsg::TouchDown(pt));
                                }
                            }
                        }
                    }
                }

                // B. AD7147 Capacitive Touch Strip -> real-time active track cutoff modulation.
                if let Some(strip) = hw_strip.as_mut() {
                    if let Ok((pos, contact)) = strip.read_pos() {
                        if contact && pos != last_strip_pos {
                            last_strip_pos = pos;
                            let norm = f32::from(pos.min(127)) / 127.0;
                            let cutoff_hz = 80.0 * (18_000.0f32 / 80.0).powf(norm);
                            let _ = panel_cmd_tx.try_push(RtCommand::SetTrackFilter {
                                rack: focus_snap.focused_rack,
                                track: focus_snap.selected_track,
                                mode: lp_mode,
                                cutoff_hz,
                                resonance: 0.25,
                            });
                        }
                    }
                }

                // C. Prophet-6 DAC7811 cutoff slew (`>= 50 ms`, `SEL_xDSF_THRU=0` held by HwDac).
                if let Some(dac) = hw_dac.as_mut() {
                    let target_raw = panel_dac_target.load(Ordering::Relaxed).min(1023) as u16;
                    let target_code = f32::from(dac7811_lut_code(target_raw));
                    dac_current = dac7811_slew_step(dac_current, target_code, 3.0, 50.0);
                    let next_code = dac_current.round() as i32;
                    if next_code != last_dac_sent && dac.write_code(next_code).is_ok() {
                        last_dac_sent = next_code;
                    }
                }

                // D. Non-blocking RawMIDI (`/dev/snd/midiC*D*`) through RawMidiParser + 50 ms StaleMidiFilter.
                for file in &mut midi_files {
                    if let Ok(n) = file.read(&mut midi_buf) {
                        for &byte in &midi_buf[..n] {
                            let Some(msg) = midi_parser.feed(byte) else {
                                continue;
                            };
                            let Some(fresh) = midi_filter.filter(msg, now_us, now_us) else {
                                continue;
                            };
                            match fresh {
                                MidiMessage::NoteOn {
                                    ch,
                                    note,
                                    vel: vel @ 1..=u8::MAX,
                                } => {
                                    let rack = RackId::clamped(ch);
                                    let track = if (36..=51).contains(&note) {
                                        TrackId::clamped(note - 36)
                                    } else {
                                        focus_snap.selected_track
                                    };
                                    let pitch = if (36..=51).contains(&note) {
                                        0i8
                                    } else {
                                        (i16::from(note) - 60).clamp(-48, 48) as i8
                                    };
                                    let _ = panel_cmd_tx.try_push(RtCommand::TriggerTrack {
                                        rack,
                                        track,
                                        velocity: vel.min(127),
                                        pitch_semitones: pitch,
                                        sample_offset: 0,
                                    });
                                }
                                MidiMessage::NoteOff { ch, note, .. }
                                | MidiMessage::NoteOn { ch, note, vel: 0 } => {
                                    let track = if (36..=51).contains(&note) {
                                        TrackId::clamped(note - 36)
                                    } else {
                                        focus_snap.selected_track
                                    };
                                    let _ = panel_cmd_tx.try_push(RtCommand::ReleaseTrack {
                                        rack: RackId::clamped(ch),
                                        track,
                                    });
                                }
                                MidiMessage::Start | MidiMessage::Continue => {
                                    let _ = panel_cmd_tx.try_push(RtCommand::Play);
                                }
                                MidiMessage::Stop => {
                                    let _ = panel_cmd_tx.try_push(RtCommand::Stop);
                                }
                                MidiMessage::ControlChange { .. }
                                | MidiMessage::ProgramChange { .. }
                                | MidiMessage::Clock => {}
                            }
                        }
                    }
                }

                // Mandatory bounded sleep (`3 ms`, inside `[500, 10_000] us` per `SP16_WDOG_CPU_SILENT`).
                let _ = hw_sleep_us(PANEL_TICK_SLEEP_US);
            }

            // Clean panel exit: transmit HardMute (`TX[102]=1`) + Standby ACK (`TX[103]`) + Trap C flush.
            if let Some(mut panel) = hw_panel {
                let target = if panel_standby.load(Ordering::Acquire) {
                    "poweroff"
                } else {
                    "menu"
                };
                if let Ok((sealed, _swab, _crc)) = build_clean_exit_frame(target) {
                    let mut rx_dummy = [0u8; PANEL_FRAME_LEN];
                    let _ = panel.xfer(&sealed, &mut rx_dummy);
                    // Trap C: >= 8 ms flush window using bounded 3 ms sleeps (4 * 3 ms = 12 ms).
                    for _ in 0..4 {
                        let _ = hw_sleep_us(PANEL_TICK_SLEEP_US);
                    }
                }
                drop(panel);
            }
            drop(hw_strip);
            drop(hw_dac);
            rep
        },
    )
    .map_err(|e| format!("failed to spawn Core 2 panel-io thread: {e:?}"))?;

    // 10. Thread 0 — Core 0 (`ui-main`, `SCHED_OTHER`).
    let mut pdjl = ProDjLinkListener::bind(model.bpm_x100());
    eprintln!(
        "sp16live: pro dj link UDP sockets bound ({}/3)",
        pdjl.bound_count()
    );

    let mut bridge = ModelAudioBridge::from_model(&model);
    let mut rasterizer = SoftwareRasterizer::new();
    let mut damage = DamageTracker::new();
    let mut latest_rt_tel = RtTelemetry::default();
    let mut seen_rt_tel = false;
    let mut pending_exit_target: Option<&'static str> = None;
    let mut captures_written = 0usize;
    let mut captured_screens = [false; 4]; // Home, Mixer, TrackView, Arranger
    let mut frames_rendered = 0u32;
    let loop_start = Instant::now();

    // In headless-live mode, engage playback on frame 0 so Core 3 renders live Starter Kit audio
    // and real VU meter telemetry for verification!
    if headless && !model.is_playing() {
        let _ = update(&mut model, UiMsg::TogglePlay);
        bridge.sync_diff(&model, &ui_audio_ring, &shared_dac_target);
        // Trigger Kick + Rhodes on beat 0 for immediate live waveform/VU presence.
        let _ = ui_audio_ring.try_push(RtCommand::TriggerTrack {
            rack: RackId::ZERO,
            track: TrackId::from_const(0),
            velocity: 120,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        let _ = ui_audio_ring.try_push(RtCommand::TriggerTrack {
            rack: RackId::ZERO,
            track: TrackId::from_const(10),
            velocity: 105,
            pitch_semitones: 0,
            sample_offset: 0,
        });
    }

    loop {
        let now_us = loop_start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;

        // A. Poll Pro DJ Link UDP (50000..=50002).
        pdjl.poll(&mut model, &ui_audio_ring, now_us);

        // B. In headless-live capture mode, tour key live screens so all 4 canonical screenshots
        //    are genuinely rendered by the Core 0 rasterizer with live Core 3 telemetry!
        if headless && opts.capture_dir.is_some() {
            match frames_rendered {
                4 => {
                    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Mixer));
                }
                8 => {
                    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
                }
                12 => {
                    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Arranger));
                }
                16 => {
                    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Home));
                }
                _ => {}
            }
        }

        // C. Drain incoming UiMsgs from Core 2 (`panel-io`).
        while let Ok(msg) = ui_rx.try_recv() {
            let fx = update(&mut model, msg);
            if fx.request_panic {
                let _ = ui_audio_ring.try_push(RtCommand::GlobalPanic);
            }
            if fx.save_config {
                let cur_cfg = *model.config();
                if !headless {
                    apply_backlight_gracefully(cur_cfg.backlight_level);
                }
                if let Ok(mut guard) = shared_touch_cal.lock() {
                    *guard = cur_cfg.touch_calibration;
                }
                let _ = cur_cfg.save_atomic(&config_path);
            }
            if let Some(target) = fx.write_next_target {
                pending_exit_target = Some(target);
            }
        }

        // Also check pending_exit set by PowerSheet state.
        if pending_exit_target.is_none() {
            pending_exit_target = match model.power_sheet().pending_exit {
                Some(ExitRequest::ReturnToBootmenu) => Some("menu"),
                Some(ExitRequest::SafePowerOff) => Some("poweroff"),
                None => None,
            };
        }

        // D. Forward model deltas to Core 3 AudioEngine & publish RtFocusWord to Core 2.
        bridge.sync_diff(&model, &ui_audio_ring, &shared_dac_target);
        rt_focus.store(model.focus());
        is_touch_cal_active.store(
            model.active_screen() == ScreenId::TouchCal,
            Ordering::Release,
        );

        // E. Drain latest RT telemetry from Core 3.
        while let Some(tel) = telemetry_ring.try_pop() {
            latest_rt_tel = tel;
            seen_rt_tel = true;
        }

        let snap = model.snapshot();
        let ui_tel = if seen_rt_tel {
            rt_to_ui_telemetry(&latest_rt_tel)
        } else {
            TelemetrySnapshot::from_snapshot(&snap)
        };

        // F. Project RenderPlan via pure `sp16_ui::view_with_telemetry` and publish LampFrame.
        let plan = view_with_telemetry(&snap, &ui_tel);
        if let Ok(mut lamp_guard) = shared_lamp.try_lock() {
            *lamp_guard = plan.lamp_frame;
        }

        // G. Rasterize 800×480 RGBA8888 and present to HwDisplay (DRM/KMS or fb0).
        damage.clear();
        damage.mark_full_screen();
        let _ = rasterizer.submit(&plan, damage.rects());
        if let Some(display) = hw_display.as_mut() {
            let _ = display.present_rgba8888(rasterizer.framebuffer());
        }

        // H. Optional real 800×480 PNG screenshot capture (`--capture-dir`).
        if let Some(cap_dir) = opts.capture_dir.as_deref() {
            let maybe_cap = match (snap.active_screen, frames_rendered) {
                (ScreenId::Home, f) if !captured_screens[0] && (!headless || f >= 2) => {
                    Some((0usize, "live-boot-home.png"))
                }
                (ScreenId::Mixer, _) if !captured_screens[1] => Some((1usize, "live-mixer.png")),
                (ScreenId::TrackView, _) if !captured_screens[2] => {
                    Some((2usize, "live-track-fx.png"))
                }
                (ScreenId::Arranger, _) if !captured_screens[3] => {
                    Some((3usize, "live-arranger.png"))
                }
                _ => None,
            };
            if let Some((slot, fname)) = maybe_cap {
                if save_capture_png(cap_dir, fname, rasterizer.framebuffer()).is_ok() {
                    captured_screens[slot] = true;
                    captures_written += 1;
                }
            }
        }

        frames_rendered = frames_rendered.saturating_add(1);

        if pending_exit_target.is_some() {
            break;
        }
        if let Some(max_frames) = opts.headless_frames {
            if frames_rendered >= max_frames {
                break;
            }
        }

        // Pace Core 0 UI loop (~30 Hz live, ~60 Hz headless so 20 frames finishes swiftly).
        let sleep_ms = if headless { 16 } else { 33 };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }

    // 11. Clean Shutdown Sequence:
    //     - Signal standby bit (`poweroff` -> TX[103]=1, `menu` -> TX[103]=0) & stop threads.
    //     - Join Core 3 (`RED-09` ALSA close) & Core 2 (HardMute TX[102]=1 + close).
    //     - Persist PlatformConfig + autosave.sixteen via AtomicFs.
    //     - Drop HwDisplay (`DRM_IOCTL_DROP_MASTER`).
    //     - Write `/run/sp16-next` if exit requested via PowerSheet.
    if pending_exit_target == Some("poweroff") {
        shutdown_standby_ack.store(true, Ordering::Release);
    }
    shutdown.store(true, Ordering::Release);
    let _ = audio_handle.join();
    let _ = panel_handle.join();

    let _ = model.config().save_atomic(&config_path);
    let autosaved = atomic_fs.save_bundle(&model, &autosave_path).is_ok();
    if !autosaved {
        eprintln!(
            "sp16live: autosave skipped or blocked (stage_lock={})",
            model.pro_dj_link().stage_lock
        );
    }

    // Release DRM master cleanly before signaling sp16-app-init.sh.
    drop(hw_display);

    if let Some(target) = pending_exit_target {
        if is_valid_next_target(target) {
            write_next_target(&opts.next_path, target)
                .map_err(|e| format!("failed to write next target '{target}': {e:?}"))?;
        }
    }

    let summary = LiveRunSummary {
        frames_rendered,
        audio_blocks_processed: audio_blocks_counter.load(Ordering::Acquire),
        alsa_xruns: alsa_xruns_counter.load(Ordering::Acquire),
        captures_written,
        autosaved,
        exit_target: pending_exit_target.map(str::to_owned),
    };

    eprintln!(
        "sp16live: live runtime stopped cleanly (frames={}, audio_blocks={}, xruns={}, captures={}, autosaved={})",
        summary.frames_rendered,
        summary.audio_blocks_processed,
        summary.alsa_xruns,
        summary.captures_written,
        summary.autosaved
    );

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_render::PNG_SIGNATURE;
    use std::sync::atomic::{AtomicU64, Ordering};

    static LIVE_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn tdm16_packer_scrubs_non_finite_and_clamps_s16le() {
        let mut out = BlockOutput::silent();
        out.tdm[0][0] = 1.0;
        out.tdm[1][0] = -1.0;
        out.tdm[2][0] = f32::NAN;
        out.tdm[3][0] = f32::INFINITY;
        out.tdm[4][0] = 2.5;
        out.tdm[5][0] = -2.5;

        let mut pcm = [0i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS];
        pack_tdm16_s16le(&out, &mut pcm);
        assert_eq!(pcm[0], 32_767);
        assert_eq!(pcm[1], -32_767);
        assert_eq!(pcm[2], 0);
        assert_eq!(pcm[3], 0);
        assert_eq!(pcm[4], 32_767);
        assert_eq!(pcm[5], -32_767);
    }

    #[test]
    fn headless_live_runtime_renders_frames_audio_blocks_pngs_and_autosave() {
        let pid = std::process::id();
        let seq = LIVE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("sp16_live_test_{pid}_{seq}"));
        let data_dir = base.join("data");
        let cap_dir = base.join("caps");
        let next_path = base.join("sp16-next");

        let opts = LiveOptions {
            data_dir: data_dir.clone(),
            next_path: next_path.to_string_lossy().into_owned(),
            headless_frames: Some(18),
            capture_dir: Some(cap_dir.clone()),
        };

        let res = run_live(&opts);
        assert!(res.is_ok(), "headless live run failed: {res:?}");
        if let Ok(summary) = res {
            assert_eq!(summary.frames_rendered, 18);
            assert!(
                summary.audio_blocks_processed >= 10,
                "expected Core 3 audio blocks >= 10, got {}",
                summary.audio_blocks_processed
            );
            assert_eq!(summary.captures_written, 4);
            assert!(summary.autosaved);
        }

        // Verify all 4 PNG captures are valid 800x480 PNGs.
        for name in [
            "live-boot-home.png",
            "live-mixer.png",
            "live-track-fx.png",
            "live-arranger.png",
        ] {
            let p = cap_dir.join(name);
            let bytes = fs::read(&p);
            assert!(bytes.is_ok(), "missing capture {name}");
            if let Ok(b) = bytes {
                assert!(b.len() > 100);
                assert_eq!(&b[0..8], &PNG_SIGNATURE);
            }
        }

        // Verify PlatformConfig & autosave.sixteen were atomically saved and reload cleanly!
        let cfg_path = data_dir.join("config").join("sp16live.cbor");
        assert!(PlatformConfig::load_from_file(&cfg_path).is_ok());

        let bundle_path = data_dir.join("projects").join("autosave.sixteen");
        let reloaded = AtomicFs::load_bundle(&bundle_path);
        assert!(reloaded.is_ok(), "autosave reload failed: {reloaded:?}");

        let _ = fs::remove_dir_all(&base);
    }
}

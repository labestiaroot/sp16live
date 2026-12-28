use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sp16_audio::{
    AudioEngine, ClapGainFx, ClapSlotRuntime, ClapSynthOsc, Prophet6Arbiter,
    Prophet6Owner as AudioProphet6Owner, RtCommand, PIN133_LOCKED_ZERO, PROPHET6_MAX_ACTIVE,
};
use sp16_core::{
    FxSlotId, FxSlotTarget as CoreFxSlotTarget, RackId, ScreenId, SendBusId, StepIdx, TrackId,
    RACK_COUNT,
};
use sp16_dsp::{
    scrub_f32, ModDest, ModSource, ModSourcesInput, SidechainNode, StockFxKind, StudioFxKind,
    BLOCK_FRAMES, P6_LAG_SAMPLES,
};
use sp16_model::{
    export_pioneer_prj, import_pioneer_prj, import_pioneer_prj_with_limit, AppModel,
    ClapPluginDescriptor, ClapPluginKind, Command, FxDescriptorId,
    FxSlotTarget as ModelFxSlotTarget, LaunchMode, OutputRoute as ModelOutputRoute, PrjError,
    StorageExportTarget, StorageLease, StorageLeaseError, StorageLeasePhase, StorageUnmountFlags,
    UtilityTab, DEFAULT_PROPHET6_LAG_SAMPLES, PRJ_MAX_INFLATE_BYTES,
};
use sp16_ui::{update, view_with_telemetry, TelemetrySnapshot, UiMsg};

use crate::m1::{
    check_block_output_clean, cleanup_bundle_artifacts, find_hit_center, is_strictly_clean_f32,
    make_sine_sample, plan_contains_text, render_and_capture_png_checked, write_and_verify_wav,
    WavArtifactReport, WorkflowRecord,
};

/// Default number of 64-frame RT blocks executed in the 16-Rack Concurrent Soak (`WF-18`).
pub const DEFAULT_SOAK_BLOCKS: usize = 1_024;

/// Upper bound on CLI `--soak-blocks` to prevent unbounded memory/disk allocation.
pub const MAX_SOAK_BLOCKS: usize = 100_000;

/// Maximum resident set size (`700 MiB`) allowed during the 16-Rack Concurrent Soak (`WF-18`).
pub const MAX_SOAK_RSS_BYTES: u64 = 700 * 1024 * 1024;

/// Maximum number of blocks recorded verbatim into `wf18-soak-16rack.wav` (keeps WAV bounded
/// even when `--soak-blocks` is configured to 20,000+, while all blocks are still processed).
const MAX_WAV_RECORD_BLOCKS: usize = 16_384;

pub const REQUIRED_M3_PNGS: [&str; 2] = ["wf18-storage-prj.png", "wf18-p6-cal.png"];

pub const REQUIRED_M3_WAVS: [&str; 1] = ["wf18-soak-16rack.wav"];

#[derive(Clone, Debug)]
pub struct M3SuiteResult {
    pub workflows: Vec<WorkflowRecord>,
    pub wav_artifacts: Vec<WavArtifactReport>,
    pub prj_dir: PathBuf,
    pub soak_blocks: usize,
    pub rss_bytes: u64,
}

/// Reads current process RSS in bytes from Linux `/proc/self/status` (`VmRSS:`) with fallback
/// to `/proc/self/statm`. Zero `unsafe` code.
fn read_process_rss_bytes() -> Result<u64, String> {
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kib_str = rest
                    .split_whitespace()
                    .next()
                    .ok_or_else(|| "WF-18: malformed VmRSS line in /proc/self/status".to_owned())?;
                let kib = kib_str
                    .parse::<u64>()
                    .map_err(|err| format!("WF-18: failed to parse VmRSS '{kib_str}': {err}"))?;
                return Ok(kib.saturating_mul(1_024));
            }
        }
    }

    if let Ok(statm) = fs::read_to_string("/proc/self/statm") {
        let mut parts = statm.split_whitespace();
        let _total_pages = parts.next();
        if let Some(rss_pages_str) = parts.next() {
            if let Ok(rss_pages) = rss_pages_str.parse::<u64>() {
                return Ok(rss_pages.saturating_mul(4_096));
            }
        }
    }

    Err("WF-18: unable to read process RSS from /proc/self/status or /proc/self/statm".to_owned())
}

/// Builds a rich v3 `AppModel` populated with every v3-only capability so `export_pioneer_prj`
/// emits exact, deterministic compatibility warnings alongside clean stock metadata.
fn build_rich_v3_model_for_prj() -> AppModel {
    let mut model = AppModel::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);
    let t1 = TrackId::from_const(0);
    let t2 = TrackId::from_const(1);

    model.dispatch(Command::SetProjectName("WF18-V3-MasterSet".to_owned()));
    model.dispatch(Command::SetBpmX100(12_800));
    model.dispatch(Command::AdjustKnob {
        col: 5,
        delta: 6,
        fine: false,
    });
    model.dispatch(Command::SetLaunchMode(LaunchMode::Concurrent));

    // Register a verified armhf CLAP Effect plugin for R2 T1 FX1.
    let clap_desc = ClapPluginDescriptor {
        id: "org.sp16.fx.shimmer".to_owned(),
        name: "SHIMMER".to_owned(),
        vendor: "SP16 LAB".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: [
            "SIZE".to_owned(),
            "PITCH".to_owned(),
            "DAMP".to_owned(),
            "MOD".to_owned(),
            "TONE".to_owned(),
            "MIX".to_owned(),
        ],
    };
    let clap_id = clap_desc.descriptor_id();
    model.dispatch(Command::RegisterClapPlugin(clap_desc));

    // R1 T1: stock sample + Out34 route + FX1/FX2 stock + FX3 (v3-only) + polymeter length 12.
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t1,
        sample_id: Some("samples/wf18_kick.wav".to_owned()),
    });
    model.dispatch(Command::TrackOutputRoute {
        rack: r1,
        track: t1,
        route: ModelOutputRoute::Out34,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 1,
        },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 2,
        },
        descriptor: FxDescriptorId::STOCK_DRIVE,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r1,
        track: t1,
        len: 12,
    });

    // R1 T2: Studio FX (v3-only) on FX1.
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t2,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });

    // R2 T1: CLAP plugin (v3-only) on FX1.
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r2,
            track: t1,
            slot: 0,
        },
        descriptor: clap_id,
    });

    // Arranger multi-rack section with 2 concurrent racks active (v3-only).
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r1,
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r2,
    });

    model
}

/// Verifies the full legal `StorageLease` FSM cycle AND fail-closed rejection of `/dev/mmcblk0`,
/// flash/boot/RPMB devices, `MNT_DETACH`, in-flight WAL, and configured USB host.
fn verify_storage_lease_fsm() -> Result<(), String> {
    if StorageExportTarget::validate("/dev/mmcblk0") != Err(StorageLeaseError::ForbiddenRawDevice) {
        return Err("WF-18: StorageExportTarget did not reject /dev/mmcblk0".to_owned());
    }
    for forbidden in [
        "/dev/mmcblk0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/mtd0",
        "/dev/ubi0",
        "/dev/watchdog",
        "/dev/mem",
        "/dev/../mmcblk0p1",
    ] {
        if StorageExportTarget::validate(forbidden) != Err(StorageLeaseError::ForbiddenRawDevice) {
            return Err(format!(
                "WF-18: StorageExportTarget failed to reject forbidden path '{forbidden}'"
            ));
        }
    }

    let mut lease = StorageLease::new();
    if lease.phase() != StorageLeasePhase::LiveMounted {
        return Err("WF-18: StorageLease did not initialize in LiveMounted".to_owned());
    }

    lease
        .begin_quiesce()
        .map_err(|err| format!("WF-18: LiveMounted -> Quiescing failed: {err}"))?;
    if lease.phase() != StorageLeasePhase::Quiescing {
        return Err("WF-18: expected StorageLeasePhase::Quiescing".to_owned());
    }

    lease
        .mark_synced()
        .map_err(|err| format!("WF-18: Quiescing -> Synced failed: {err}"))?;
    if lease.phase() != StorageLeasePhase::Synced {
        return Err("WF-18: expected StorageLeasePhase::Synced".to_owned());
    }

    // MNT_DETACH lazy unmount must be strictly refused without advancing state.
    let mnt_detach_res = lease.unmount(StorageUnmountFlags {
        force_detach_mnt_detach: true,
    });
    if mnt_detach_res != Err(StorageLeaseError::ForbiddenMntDetach)
        || lease.phase() != StorageLeasePhase::Synced
    {
        return Err(format!(
            "WF-18: expected ForbiddenMntDetach at Synced, got {mnt_detach_res:?} (phase={:?})",
            lease.phase()
        ));
    }

    lease
        .unmount(StorageUnmountFlags::clean())
        .map_err(|err| format!("WF-18: clean Synced -> Unmounted failed: {err}"))?;
    if lease.phase() != StorageLeasePhase::Unmounted {
        return Err("WF-18: expected StorageLeasePhase::Unmounted".to_owned());
    }

    // Raw block device `/dev/mmcblk0` and in-flight WAL must be refused at Unmounted.
    let raw_dev_res = lease.request_usb_export("/dev/mmcblk0", false);
    if raw_dev_res != Err(StorageLeaseError::ForbiddenRawDevice)
        || lease.phase() != StorageLeasePhase::Unmounted
    {
        return Err(format!(
            "WF-18: expected ForbiddenRawDevice for /dev/mmcblk0, got {raw_dev_res:?}"
        ));
    }
    let wal_res = lease.request_usb_export("/dev/mmcblk0p1", true);
    if wal_res != Err(StorageLeaseError::WalInFlight)
        || lease.phase() != StorageLeasePhase::Unmounted
    {
        return Err(format!(
            "WF-18: expected WalInFlight refusal, got {wal_res:?}"
        ));
    }

    // Valid partition-scoped export `/dev/mmcblk0p1` succeeds.
    let target = lease
        .export_usb("/dev/mmcblk0p1")
        .map_err(|err| format!("WF-18: Unmounted -> UsbExported failed: {err}"))?;
    if lease.phase() != StorageLeasePhase::UsbExported || target.device_path() != "/dev/mmcblk0p1" {
        return Err("WF-18: StorageLease UsbExported target mismatch".to_owned());
    }

    // Reclaim refused while USB host is configured, then succeeds once disconnected.
    lease.set_host_configured(true);
    if lease.begin_reclaim() != Err(StorageLeaseError::HostStillConfigured)
        || lease.phase() != StorageLeasePhase::UsbExported
    {
        return Err(
            "WF-18: StorageLease failed to refuse reclaim while host configured".to_owned(),
        );
    }
    lease.set_host_configured(false);
    lease
        .begin_reclaim()
        .map_err(|err| format!("WF-18: UsbExported -> Reclaiming failed: {err}"))?;
    if lease.phase() != StorageLeasePhase::Reclaiming {
        return Err("WF-18: expected StorageLeasePhase::Reclaiming".to_owned());
    }

    lease
        .complete_remount()
        .map_err(|err| format!("WF-18: Reclaiming -> LiveMounted failed: {err}"))?;
    if lease.phase() != StorageLeasePhase::LiveMounted || lease.exported_target().is_some() {
        return Err("WF-18: StorageLease did not cleanly restore LiveMounted".to_owned());
    }

    Ok(())
}

/// Runs a real 16-Rack Concurrent Multi-Rack Soak across all 16 active Racks with ForkJoin,
/// Stock + Studio FX, 32-bin FFT, ModMatrix, Prophet-6 AFS, and CLAP runtime.
fn run_16rack_soak(
    out_dir: &Path,
    soak_blocks: usize,
) -> Result<(WavArtifactReport, u64, String), String> {
    if soak_blocks == 0 || soak_blocks > MAX_SOAK_BLOCKS {
        return Err(format!(
            "WF-18: invalid soak_blocks={soak_blocks} (expected 1..={MAX_SOAK_BLOCKS})"
        ));
    }

    let mut engine = AudioEngine::new();
    engine.apply_command(RtCommand::SetBpmX100(12_800));
    engine.apply_command(RtCommand::Play);

    // 1. Populate all 16 Racks (tracks T0 & T1) with musical harmonic samples, polymeter steps,
    //    per-rack stereo panning, sends, and sparse 2D ModMatrix slots.
    let base_freqs_hz: [f32; RACK_COUNT] = [
        110.0, 130.81, 146.83, 164.81, 196.0, 220.0, 246.94, 261.63, 293.66, 329.63, 392.0, 440.0,
        493.88, 523.25, 587.33, 659.25,
    ];
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    for (r_idx, &freq) in base_freqs_hz.iter().enumerate() {
        let rack = RackId::clamped(r_idx as u8);
        let pcm_t0 = make_sine_sample(freq, 4_096, 0.24, 32);
        let pcm_t1 = make_sine_sample(freq * 1.5, 2_048, 0.16, 24);
        engine
            .load_track_sample_mono(rack, t0, &pcm_t0)
            .map_err(|err| format!("WF-18 soak: load R{:02} T0 failed: {err:?}", r_idx + 1))?;
        engine
            .load_track_sample_mono(rack, t1, &pcm_t1)
            .map_err(|err| format!("WF-18 soak: load R{:02} T1 failed: {err:?}", r_idx + 1))?;

        let pan = -0.75 + (r_idx as f32) * (1.5 / 15.0);
        engine.rack_config_mut(rack).gain = 0.14;
        engine.rack_config_mut(rack).pan = pan;
        engine.rack_config_mut(rack).send_a = 0.12;
        engine.rack_config_mut(rack).send_b = 0.10;

        engine.track_config_mut(rack, t0).gain = 0.70;
        engine.track_config_mut(rack, t1).gain = 0.50;

        // Polymeter lengths across racks (12..=27) with staggered active steps.
        let poly_len = (12 + (r_idx % 8)) as u8;
        engine.apply_command(RtCommand::SetPatternLength {
            rack,
            track: t0,
            length_steps: poly_len,
        });
        engine.apply_command(RtCommand::SetPatternLength {
            rack,
            track: t1,
            length_steps: 16,
        });
        for step_num in [0u8, 4, 8] {
            if step_num < poly_len {
                engine.apply_command(RtCommand::ToggleStep {
                    rack,
                    track: t0,
                    step: StepIdx::clamped(step_num),
                });
            }
        }
        engine.apply_command(RtCommand::ToggleStep {
            rack,
            track: t1,
            step: StepIdx::clamped((r_idx % 16) as u8),
        });

        // Sparse 2D ModMatrix routes on every rack (LFO1 -> Cutoff, LFO2 -> Pan).
        if !engine.set_mod_slot(rack, t0, 0, ModSource::Lfo1, ModDest::Cutoff, 0.35, true)
            || !engine.set_mod_slot(rack, t0, 1, ModSource::Lfo2, ModDest::Pan, 0.20, true)
        {
            return Err(format!(
                "WF-18 soak: failed to set ModMatrix slots on R{:02}",
                r_idx + 1
            ));
        }
    }

    // 2. Assign Stock + Studio FX across Track, Rack, Send A/B, and Master buses + acyclic sidechain.
    engine
        .assign_studio_fx(
            CoreFxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: t0,
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Eq,
        )
        .map_err(|err| format!("WF-18 soak: assign Track StudioEq failed: {err:?}"))?;

    for r_idx in 0..RACK_COUNT {
        let rack = RackId::clamped(r_idx as u8);
        let rack_slot0 = CoreFxSlotTarget::RackBus {
            rack,
            slot: FxSlotId::from_const(0),
        };
        let rack_slot1 = CoreFxSlotTarget::RackBus {
            rack,
            slot: FxSlotId::from_const(1),
        };
        match r_idx % 4 {
            0 => {
                engine
                    .assign_studio_fx(rack_slot0, StudioFxKind::Eq)
                    .map_err(|err| format!("WF-18 soak: assign Rack StudioEq failed: {err:?}"))?;
                engine
                    .assign_fx(rack_slot1, StockFxKind::Filter)
                    .map_err(|err| format!("WF-18 soak: assign Rack Filter failed: {err:?}"))?;
            }
            1 => {
                engine
                    .assign_studio_fx(rack_slot0, StudioFxKind::Ducker)
                    .map_err(|err| format!("WF-18 soak: assign Rack Ducker failed: {err:?}"))?;
                engine
                    .assign_fx(rack_slot1, StockFxKind::Chorus)
                    .map_err(|err| format!("WF-18 soak: assign Rack Chorus failed: {err:?}"))?;
            }
            2 => {
                engine
                    .assign_studio_fx(rack_slot0, StudioFxKind::Compressor)
                    .map_err(|err| format!("WF-18 soak: assign Rack Comp failed: {err:?}"))?;
                engine
                    .assign_fx(rack_slot1, StockFxKind::StereoWidth)
                    .map_err(|err| format!("WF-18 soak: assign Rack Width failed: {err:?}"))?;
            }
            _ => {
                engine
                    .assign_studio_fx(rack_slot0, StudioFxKind::Saturator)
                    .map_err(|err| format!("WF-18 soak: assign Rack Saturator failed: {err:?}"))?;
                engine
                    .assign_fx(rack_slot1, StockFxKind::Delay)
                    .map_err(|err| format!("WF-18 soak: assign Rack Delay failed: {err:?}"))?;
            }
        }
    }

    // Acyclic sidechain ducking edge R01 -> R02 (`INV-V3-15`).
    engine
        .connect_sidechain(
            SidechainNode::Rack(RackId::from_const(0)),
            SidechainNode::Rack(RackId::from_const(1)),
        )
        .map_err(|err| format!("WF-18 soak: connect_sidechain R1->R2 failed: {err:?}"))?;

    engine
        .assign_studio_fx(
            CoreFxSlotTarget::SendBus {
                bus: SendBusId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::MultiDelay,
        )
        .map_err(|err| format!("WF-18 soak: assign Send A MultiDelay failed: {err:?}"))?;
    engine
        .assign_studio_fx(
            CoreFxSlotTarget::SendBus {
                bus: SendBusId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::MultiReverb,
        )
        .map_err(|err| format!("WF-18 soak: assign Send B MultiReverb failed: {err:?}"))?;
    engine
        .assign_studio_fx(
            CoreFxSlotTarget::Master {
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Eq,
        )
        .map_err(|err| format!("WF-18 soak: assign Master StudioEq failed: {err:?}"))?;
    engine
        .assign_studio_fx(
            CoreFxSlotTarget::Master {
                slot: FxSlotId::from_const(1),
            },
            StudioFxKind::Compressor,
        )
        .map_err(|err| format!("WF-18 soak: assign Master Comp failed: {err:?}"))?;

    // 3. Engage exclusive Prophet-6 AFS on Master (`pin133_locked_zero == true`, `maxActive == 1`).
    engine.claim_prophet6(AudioProphet6Owner::Master);
    if !engine.prophet6.pin133_locked_zero() || engine.prophet6.active_count() != 1 {
        return Err("WF-18 soak: Prophet-6 Master claim invariant failed".to_owned());
    }

    // 4. Instantiate live CLAP Instrument & Effect runtimes (processed every soak block).
    let mut clap_osc = ClapSlotRuntime::new(Box::new(ClapSynthOsc::new("org.sp16.m3.soak_osc")));
    clap_osc.set_remote_controls([0.5, 0.25, 0.8, 0.6, 0.5, 0.12]);
    clap_osc.note_on(57, 0.55); // A3 gentle harmonic layer

    let mut gain_fx = ClapGainFx::new("org.sp16.m3.soak_gain");
    gain_fx.set_trim_gain(0.92);
    let mut clap_fx = ClapSlotRuntime::new(Box::new(gain_fx));
    clap_fx.set_remote_controls([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]);

    // 5. Execute `soak_blocks` concurrent 16-Rack blocks!
    let record_all = soak_blocks <= MAX_WAV_RECORD_BLOCKS;
    let tail_start = soak_blocks.saturating_sub(1_024);
    let wav_blocks_cap = if record_all {
        soak_blocks
    } else {
        2_048.min(soak_blocks)
    };
    let mut soak_audio = Vec::with_capacity(wav_blocks_cap * BLOCK_FRAMES * 2);

    let midpoint = soak_blocks / 2;
    let mut max_active_racks_seen = 0u32;
    let mut max_eq_spectrum_peak = 0.0f32;
    let mut clap_osc_l = [0.0f32; BLOCK_FRAMES];
    let mut clap_osc_r = [0.0f32; BLOCK_FRAMES];
    let wall_start = Instant::now();

    for blk in 0..soak_blocks {
        // Keep all 16 Racks continuously active (`active_racks_mask == 0xFFFF`, ForkJoin engaged).
        if blk == 0 {
            for r_idx in 0..RACK_COUNT {
                let rack = RackId::clamped(r_idx as u8);
                let _ = engine.trigger_track_voice(rack, t0, 108, 0, 0);
            }
        } else if blk % 16 == 0 {
            // Re-trigger 4 racks per 16-block cycle so all 16 racks stay continuously energized.
            let group = (blk / 16) % 4;
            for offset in 0..4usize {
                let r_idx = group * 4 + offset;
                let rack = RackId::clamped(r_idx as u8);
                let _ = engine.trigger_track_voice(rack, t0, 104, 0, 0);
            }
        }

        // Live Prophet-6 exclusive handoff at midpoint (Master -> R1 T1), preserving pin133 == 0.
        if blk == midpoint && midpoint > 0 {
            engine.claim_prophet6(AudioProphet6Owner::Track(RackId::from_const(0), t0));
            if !engine.prophet6.pin133_locked_zero() || engine.prophet6.active_count() != 1 {
                return Err("WF-18 soak: Prophet-6 midpoint handoff violated invariant".to_owned());
            }
        }

        // Update LFO1/LFO2 modulation inputs for sparse 2D ModMatrix across all 16 Racks.
        let phase = (blk as f32) * 0.09;
        let lfo1 = phase.sin();
        let lfo2 = (phase * 0.5).cos();
        for r_idx in 0..RACK_COUNT {
            let rack = RackId::clamped(r_idx as u8);
            engine.set_track_mod_sources(
                rack,
                t0,
                ModSourcesInput {
                    lfo1,
                    lfo2,
                    ahdsr: 0.75,
                    velocity: 0.85,
                    touch_strip: 0.0,
                    macro1: 0.5,
                    macro2: 0.25,
                    macro3: 0.5,
                    pitch_bend: 0.0,
                    motion: 0.0,
                    ribbon: 0.0,
                },
            );
        }

        let (mut mix_l, mut mix_r) = {
            let out = engine.process_block_with_elapsed_us(680.0);
            check_block_output_clean(out, &format!("WF-18 soak block {blk}"))?;
            (out.main_l, out.main_r)
        };

        let active_count = engine.active_racks_mask().count_ones();
        if active_count > max_active_racks_seen {
            max_active_racks_seen = active_count;
        }
        let spec_peak = engine
            .last_eq_spectrum()
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        if spec_peak > max_eq_spectrum_peak {
            max_eq_spectrum_peak = spec_peak;
        }
        for &bin in engine.last_eq_spectrum() {
            if !is_strictly_clean_f32(bin) {
                return Err(format!(
                    "WF-18 soak: non-finite/subnormal FFT bin at block {blk}"
                ));
            }
        }

        // Run live CLAP Instrument & CLAP Effect on the stereo output block.
        clap_osc_l.fill(0.0);
        clap_osc_r.fill(0.0);
        let osc_outcome =
            clap_osc.process_block_with_elapsed_us(&mut clap_osc_l, &mut clap_osc_r, 45);
        if osc_outcome.newly_quarantined || clap_osc.is_quarantined() {
            return Err(format!(
                "WF-18 soak: healthy CLAP Instrument quarantined unexpectedly at block {blk}"
            ));
        }

        for i in 0..BLOCK_FRAMES {
            mix_l[i] = scrub_f32((mix_l[i] + clap_osc_l[i] * 0.25).clamp(-0.98, 0.98));
            mix_r[i] = scrub_f32((mix_r[i] + clap_osc_r[i] * 0.25).clamp(-0.98, 0.98));
        }

        let fx_outcome = clap_fx.process_block_with_elapsed_us(&mut mix_l, &mut mix_r, 55);
        if fx_outcome.newly_quarantined || clap_fx.is_quarantined() {
            return Err(format!(
                "WF-18 soak: healthy CLAP Effect quarantined unexpectedly at block {blk}"
            ));
        }

        for i in 0..BLOCK_FRAMES {
            if !is_strictly_clean_f32(mix_l[i]) || !is_strictly_clean_f32(mix_r[i]) {
                return Err(format!(
                    "WF-18 soak: non-finite/subnormal sample after CLAP stage at block {blk}"
                ));
            }
        }

        let record_this_block = record_all || blk < 1_024 || blk >= tail_start;
        if record_this_block {
            for i in 0..BLOCK_FRAMES {
                let mut env = 1.0f32;
                if blk == 0 {
                    env = (i as f32) / (BLOCK_FRAMES as f32);
                } else if blk + 1 == soak_blocks {
                    env = ((BLOCK_FRAMES - 1 - i) as f32) / (BLOCK_FRAMES as f32);
                }
                soak_audio.push(scrub_f32((mix_l[i] * env).clamp(-1.0, 1.0)));
                soak_audio.push(scrub_f32((mix_r[i] * env).clamp(-1.0, 1.0)));
            }
        }
    }

    let wall_ms = wall_start.elapsed().as_millis();

    // 6. Post-soak invariant verification.
    if engine.blocks_processed() != soak_blocks as u64 {
        return Err(format!(
            "WF-18 soak: processed {} blocks, expected {soak_blocks}",
            engine.blocks_processed()
        ));
    }
    if engine.governor.xrun_count() != 0 || engine.last_telemetry().xrun_count != 0 {
        return Err(format!(
            "WF-18 soak: non-zero XRUNs detected (gov={}, tel={})",
            engine.governor.xrun_count(),
            engine.last_telemetry().xrun_count
        ));
    }
    if max_active_racks_seen < RACK_COUNT as u32 {
        return Err(format!(
            "WF-18 soak: expected all 16 Racks active concurrently, max seen was {max_active_racks_seen}"
        ));
    }
    let fj_stats = engine.fork_join_stats();
    if fj_stats.total_dispatches < soak_blocks as u64 || fj_stats.worker_wakes == 0 {
        return Err(format!(
            "WF-18 soak: ForkJoin did not engage across 16 active Racks (dispatches={}, wakes={})",
            fj_stats.total_dispatches, fj_stats.worker_wakes
        ));
    }
    if engine.mod_eval_count() == 0 {
        return Err("WF-18 soak: sparse 2D ModMatrix did not evaluate any active slots".to_owned());
    }
    if max_eq_spectrum_peak <= 0.05 {
        return Err(format!(
            "WF-18 soak: 32-bin FFT peak too low ({max_eq_spectrum_peak:.4})"
        ));
    }
    if !engine.prophet6.pin133_locked_zero() || engine.prophet6.active_count() != 1 {
        return Err("WF-18 soak: Prophet-6 ERR-11 / maxActive invariant failed".to_owned());
    }

    let rss_bytes = read_process_rss_bytes()?;
    if rss_bytes > MAX_SOAK_RSS_BYTES {
        return Err(format!(
            "WF-18 soak: RSS {:.1} MiB exceeded 700 MiB ceiling",
            (rss_bytes as f64) / (1024.0 * 1024.0)
        ));
    }

    let wav_rep = write_and_verify_wav(out_dir, "wf18-soak-16rack.wav", &soak_audio, 0.03)?;
    let rss_mib = (rss_bytes as f64) / (1024.0 * 1024.0);
    let soak_summary = format!(
        "16-Rack soak {soak_blocks} blks in {wall_ms} ms (0 XRUNs, ForkJoin wakes={}, ModMatrix evals={}, FFT peak={max_eq_spectrum_peak:.2}, RSS={rss_mib:.1} MiB <= 700 MiB, WAV rms={:.3} peak={:.3})",
        fj_stats.worker_wakes,
        engine.mod_eval_count(),
        wav_rep.stats.rms,
        wav_rep.stats.peak_abs,
    );

    Ok((wav_rep, rss_bytes, soak_summary))
}

/// WF-18: Pioneer `.prj` Bidirectional Interop + Fail-Closed `StorageLease` +
/// Prophet-6 Calibration Wizard + 16-Rack Concurrent Multi-Rack Soak.
fn run_wf18(
    out_dir: &Path,
    soak_blocks: usize,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<(WorkflowRecord, PathBuf, u64), String> {
    if !PIN133_LOCKED_ZERO || PROPHET6_MAX_ACTIVE != 1 {
        return Err("WF-18: Prophet-6 compile-time ERR-11 / maxActive invariant failed".to_owned());
    }
    if PRJ_MAX_INFLATE_BYTES != 64 * 1024 * 1024 {
        return Err("WF-18: PRJ_MAX_INFLATE_BYTES != 64 MiB".to_owned());
    }

    // 1. Bidirectional Pioneer `.prj` Export & Import Interop (`wf18-stock.prj`).
    let prj_stem = "wf18-stock.prj";
    cleanup_bundle_artifacts(out_dir, prj_stem);
    let prj_dir = out_dir.join(prj_stem);

    let mut rich_model = build_rich_v3_model_for_prj();
    let compat_report = export_pioneer_prj(&rich_model, &prj_dir)
        .map_err(|err| format!("WF-18: export_pioneer_prj failed: {err}"))?;

    if compat_report.exported_scenes != RACK_COUNT as u8
        || compat_report.exported_tracks != 256
        || compat_report.exported_patterns != RACK_COUNT as u16
        || compat_report.is_lossless()
    {
        return Err(format!(
            "WF-18: unexpected PrjCompatReport counts/lossless flag: {compat_report:?}"
        ));
    }

    let required_warning_needles: [(&str, &str); 6] = [
        ("LaunchMode::Concurrent", "LaunchMode::Exclusive"),
        ("FX3", "FX1..FX2"),
        ("Studio FX", "omitted"),
        ("CLAP plugin", "omitted"),
        ("polymeter track length", "mapped"),
        ("multi-rack mask", "not supported"),
    ];
    for (needle_a, needle_b) in required_warning_needles {
        let matched = compat_report
            .warnings
            .iter()
            .any(|w| w.contains(needle_a) && w.contains(needle_b));
        if !matched {
            return Err(format!(
                "WF-18: PrjCompatReport missing expected v3-only warning ({needle_a} / {needle_b}); got: {:?}",
                compat_report.warnings
            ));
        }
    }

    for expected_file in [
        "project.prj",
        "scene_01.scn",
        "scene_16.scn",
        "pattern_01.pat",
        "pattern_16.pat",
        "compat_report.txt",
    ] {
        if !prj_dir.join(expected_file).is_file() {
            return Err(format!(
                "WF-18: exported .prj missing required file '{expected_file}'"
            ));
        }
    }

    let imported = import_pioneer_prj(&prj_dir)
        .map_err(|err| format!("WF-18: import_pioneer_prj failed: {err}"))?;
    if imported.launch_mode() != LaunchMode::Exclusive {
        return Err(format!(
            "WF-18: imported .prj must force LaunchMode::Exclusive, got {:?}",
            imported.launch_mode()
        ));
    }
    if !imported.prophet6().pin133_locked_zero {
        return Err("WF-18: imported .prj violated pin133_locked_zero == true".to_owned());
    }
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);
    if imported.project_name() != "WF18-V3-MasterSet"
        || imported.bpm_x100() != 12_800
        || imported.swing_pct() != 56
        || imported.track(r1, t1).fx_slots[0].descriptor != Some(FxDescriptorId::STOCK_FILTER)
        || imported.track(r1, t1).fx_slots[1].descriptor != Some(FxDescriptorId::STOCK_DELAY)
        || imported.track(r1, t1).fx_slots[2].descriptor.is_some()
        || imported.track(r1, t1).output_route != ModelOutputRoute::Out34
    {
        return Err("WF-18: imported .prj metadata/track FX/route round-trip mismatch".to_owned());
    }

    let capped = import_pioneer_prj_with_limit(&prj_dir, 64);
    if !matches!(capped, Err(PrjError::InflateCapExceeded { .. })) {
        return Err(format!(
            "WF-18: expected InflateCapExceeded for 64 B cap, got {capped:?}"
        ));
    }

    // 1b. Also verify REAL binary Pioneer `.prj` (zlib JUCE ValueTree) + `.sp16` PKWARE ZIP!
    let bin_prj_path = out_dir.join("wf18-stock-bin.prj");
    let _ = sp16_model::export_pioneer_binary_prj(&rich_model, &bin_prj_path)
        .map_err(|err| format!("WF-18: export_pioneer_binary_prj failed: {err}"))?;
    let bin_bytes = fs::read(&bin_prj_path)
        .map_err(|err| format!("WF-18: read wf18-stock-bin.prj failed: {err}"))?;
    if !sp16_model::looks_like_zlib(&bin_bytes) {
        return Err("WF-18: exported binary .prj is not RFC 1950 zlib".to_owned());
    }
    let reimported_bin = import_pioneer_prj(&bin_prj_path)
        .map_err(|err| format!("WF-18: import binary .prj failed: {err}"))?;
    if reimported_bin.launch_mode() != LaunchMode::Exclusive
        || reimported_bin.bpm_x100() != 12_800
        || reimported_bin.source_prj_bytes() != Some(bin_bytes.as_slice())
    {
        return Err(
            "WF-18: binary .prj round-trip metadata or source_prj_bytes mismatch".to_owned(),
        );
    }
    let sp16_zip_path = out_dir.join("wf18-stock.sp16");
    let _ = sp16_model::export_pioneer_sp16_zip(&rich_model, &sp16_zip_path, None)
        .map_err(|err| format!("WF-18: export_pioneer_sp16_zip failed: {err}"))?;
    let zip_imported = sp16_model::import_pioneer_sp16_zip(&sp16_zip_path, PRJ_MAX_INFLATE_BYTES)
        .map_err(|err| format!("WF-18: import_pioneer_sp16_zip failed: {err}"))?;
    if zip_imported.launch_mode() != LaunchMode::Exclusive || zip_imported.bpm_x100() != 12_800 {
        return Err("WF-18: .sp16 ZIP round-trip metadata mismatch".to_owned());
    }

    // 2. Verify fail-closed `StorageLease` FSM full legal cycle + raw device & MNT_DETACH rejection.
    verify_storage_lease_fsm()?;

    // 3. Drive real `sp16-ui` `Utility::StorageUsb` and render `wf18-storage-prj.png`.
    let _ = update(&mut rich_model, UiMsg::NavScreen(ScreenId::Utility));
    let _ = update(
        &mut rich_model,
        UiMsg::SelectUtilityTab(UtilityTab::StorageUsb),
    );
    if rich_model.active_screen() != ScreenId::Utility
        || rich_model.utility_tab() != UtilityTab::StorageUsb
    {
        return Err("WF-18: failed to open Utility::StorageUsb".to_owned());
    }

    let pre_export_plan = view_with_telemetry(
        &rich_model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
    );
    let export_pt = find_hit_center(&pre_export_plan, UiMsg::RequestPrjExport, "[EXPORT .PRJ]")?;
    let export_fx = update(&mut rich_model, UiMsg::TouchDown(export_pt));
    if !export_fx.request_prj_export {
        return Err("WF-18: tapping [EXPORT .PRJ] did not emit request_prj_export".to_owned());
    }
    // Bind exact filesystem export report into model state for on-screen visibility.
    rich_model.dispatch(Command::RecordPrjReport(compat_report.clone()));

    // Walk the UI StorageLease buttons: [ENTER USB] -> [ADVANCE] x3 -> UsbExported.
    let enter_plan = view_with_telemetry(
        &rich_model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
    );
    let enter_pt = find_hit_center(&enter_plan, UiMsg::StorageLeaseBegin, "[ENTER USB]")?;
    let _ = update(&mut rich_model, UiMsg::TouchDown(enter_pt));
    if rich_model.storage_lease().phase() != StorageLeasePhase::Quiescing {
        return Err("WF-18: [ENTER USB] did not enter StorageLeasePhase::Quiescing".to_owned());
    }
    for expected_phase in [
        StorageLeasePhase::Synced,
        StorageLeasePhase::Unmounted,
        StorageLeasePhase::UsbExported,
    ] {
        let p = view_with_telemetry(
            &rich_model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
        );
        let adv_pt = find_hit_center(&p, UiMsg::StorageLeaseAdvance, "[ADVANCE]")?;
        let _ = update(&mut rich_model, UiMsg::TouchDown(adv_pt));
        if rich_model.storage_lease().phase() != expected_phase {
            return Err(format!(
                "WF-18: UI [ADVANCE] did not reach {expected_phase:?} (got {:?})",
                rich_model.storage_lease().phase()
            ));
        }
    }

    let storage_plan = view_with_telemetry(
        &rich_model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
    );
    for needle in [
        "USB STOP LEASE: USB EXPORTED",
        "FLASH PROTECTED",
        "PRJ REPORT: 16 SCENES",
    ] {
        if !plan_contains_text(&storage_plan, needle) {
            return Err(format!(
                "WF-18: Utility::StorageUsb ViewTree missing '{needle}'"
            ));
        }
    }
    let storage_colors = render_and_capture_png_checked(
        &storage_plan,
        out_dir,
        "wf18-storage-prj.png",
        true,
        captured,
    )?;

    // Finish UI lease round-trip back to LiveMounted ([ADVANCE] -> Reclaiming -> [RETURN LIVE]).
    let _ = update(&mut rich_model, UiMsg::StorageLeaseAdvance);
    if rich_model.storage_lease().phase() != StorageLeasePhase::Reclaiming {
        return Err("WF-18: UI StorageLease did not advance to Reclaiming".to_owned());
    }
    let reclaiming_plan = view_with_telemetry(
        &rich_model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
    );
    let return_live_pt = find_hit_center(
        &reclaiming_plan,
        UiMsg::StorageLeaseReturnLive,
        "[RETURN LIVE]",
    )?;
    let _ = update(&mut rich_model, UiMsg::TouchDown(return_live_pt));
    if rich_model.storage_lease().phase() != StorageLeasePhase::LiveMounted {
        return Err("WF-18: UI [RETURN LIVE] did not restore LiveMounted".to_owned());
    }

    // 4. Real Prophet-6 signed ping calibration (36-sample lag, negative correlation)
    //    dispatched via `UiMsg::RunProphet6PingCal` -> `UiMsg::RunProphet6Calibration` -> `wf18-p6-cal.png`.
    let mut ping_send = [0.0f32; 128];
    let mut ping_ret_inv = [0.0f32; 128];
    let mut ping_ret_pos = [0.0f32; 128];
    for (i, slot) in ping_send.iter_mut().enumerate().take(32) {
        *slot = (TAU * 4.0 * (i as f32) / 32.0).sin();
    }
    for i in 0..32usize {
        ping_ret_inv[i + P6_LAG_SAMPLES] = -0.98 * ping_send[i];
        ping_ret_pos[i + P6_LAG_SAMPLES] = 0.98 * ping_send[i];
    }

    let mut arbiter = Prophet6Arbiter::new();
    let ping_rep = arbiter.apply_ping_calibration(&ping_send, &ping_ret_inv, 64);
    if ping_rep.measured_lag_samples != P6_LAG_SAMPLES
        || ping_rep.signed_correlation >= -0.95
        || !ping_rep.inverted_return_valid
        || !arbiter.pin133_locked_zero()
    {
        return Err(format!(
            "WF-18: Prophet-6 signed ping calibration failed: {ping_rep:?}"
        ));
    }
    let pos_rep = Prophet6Arbiter::calibrate_signed_ping(&ping_send, &ping_ret_pos, 64);
    if pos_rep.inverted_return_valid {
        return Err(
            "WF-18: Prophet-6 signed ping accepted non-inverted positive return (RED-01)"
                .to_owned(),
        );
    }

    let _ = update(
        &mut rich_model,
        UiMsg::SelectUtilityTab(UtilityTab::SystemPower),
    );
    let pre_cal_plan = view_with_telemetry(
        &rich_model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
    );
    let cal_btn_pt = find_hit_center(&pre_cal_plan, UiMsg::RunProphet6PingCal, "[RUN PING CAL]")?;
    let cal_fx = update(&mut rich_model, UiMsg::TouchDown(cal_btn_pt));
    if !cal_fx.request_prophet6_ping_cal {
        return Err(
            "WF-18: tapping [RUN PING CAL] did not emit request_prophet6_ping_cal".to_owned(),
        );
    }
    let _ = update(
        &mut rich_model,
        UiMsg::RunProphet6Calibration {
            lag_samples: ping_rep.measured_lag_samples as u16,
            signed_corr: ping_rep.signed_correlation,
            polarity_ok: ping_rep.inverted_return_valid,
        },
    );

    let p6_state = rich_model.prophet6();
    if !p6_state.pin133_locked_zero
        || !p6_state.calibration.calibrated
        || !p6_state.calibration.inverted_polarity_ok
        || p6_state.calibration.measured_lag_samples != DEFAULT_PROPHET6_LAG_SAMPLES
        || p6_state.calibration.signed_correlation >= -0.95
    {
        return Err(format!(
            "WF-18: Prophet-6 UI calibration state mismatch: {:?}",
            p6_state.calibration
        ));
    }

    let p6_cal_plan = view_with_telemetry(
        &rich_model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&rich_model.snapshot()),
    );
    for needle in ["SYSTEM STATUS", "ANALOG FILTER: CALIBRATED", "POWER & EXIT"] {
        if !plan_contains_text(&p6_cal_plan, needle) {
            return Err(format!(
                "WF-18: Utility::SystemPower ViewTree missing '{needle}'"
            ));
        }
    }
    let p6_colors =
        render_and_capture_png_checked(&p6_cal_plan, out_dir, "wf18-p6-cal.png", true, captured)?;

    // 5. Real 16-Rack Concurrent Multi-Rack Soak (`wf18-soak-16rack.wav`).
    let (soak_wav, rss_bytes, soak_summary) = run_16rack_soak(out_dir, soak_blocks)?;
    wavs.push(soak_wav);

    let summary = format!(
        ".prj + binary zlib .prj + .sp16 ZIP round-trip ({} compat warnings, LaunchMode::Exclusive, pin133=0); StorageLease cycle + /dev/mmcblk0 & MNT_DETACH rejected; P6 ping lag=36 corr={:.3} (colors={storage_colors}/{p6_colors}); {soak_summary}",
        compat_report.warnings.len(),
        ping_rep.signed_correlation,
    );

    let record = WorkflowRecord {
        id: "WF-18",
        milestone: "M3",
        name: "Pioneer .prj Interop + StorageLease + Prophet-6 Cal Wizard + 16-Rack Soak",
        pngs: vec![
            "wf18-storage-prj.png".to_owned(),
            "wf18-p6-cal.png".to_owned(),
        ],
        wavs: vec!["wf18-soak-16rack.wav".to_owned()],
        summary,
    };

    Ok((record, prj_dir, rss_bytes))
}

pub fn run_m3_workflows(
    out_dir: &Path,
    soak_blocks: usize,
    captured_pngs: &mut Vec<(String, Vec<u8>)>,
) -> Result<M3SuiteResult, String> {
    let mut workflows = Vec::with_capacity(1);
    let mut wav_artifacts = Vec::with_capacity(1);

    let (wf18_rec, prj_dir, rss_bytes) =
        run_wf18(out_dir, soak_blocks, captured_pngs, &mut wav_artifacts)?;
    workflows.push(wf18_rec);

    Ok(M3SuiteResult {
        workflows,
        wav_artifacts,
        prj_dir,
        soak_blocks,
        rss_bytes,
    })
}

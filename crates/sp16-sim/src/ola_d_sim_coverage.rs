#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::m1::{
    run_m1_workflows, write_w2g_report_json, WorkflowScope, REQUIRED_M1_PNGS, REQUIRED_M1_WAVS,
};
use crate::m2::{run_m2_workflows, REQUIRED_M2_PNGS, REQUIRED_M2_WAVS};
use crate::m3::{run_m3_workflows, REQUIRED_M3_PNGS, REQUIRED_M3_WAVS};
use crate::smoke::{
    default_out_dir, run_headless_smoke_with_options, run_headless_smoke_with_scope,
    REQUIRED_SCREEN_PNGS,
};
use crate::w3::{run_w3_workflows, REQUIRED_W3_PNGS, REQUIRED_W3_WAVS};
use crate::wav::{
    encode_wav_stereo_f32, verify_wav_stereo_pcm16, write_wav_stereo_f32, WAV_SAMPLE_RATE_HZ,
};
use crate::{parse_cli_args, parse_soak_blocks, CliAction, DEFAULT_SOAK_BLOCKS};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let pid = std::process::id();
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    env::temp_dir().join(format!("sp16_sim_cov_{tag}_{pid}_{n}"))
}

#[test]
fn cli_parse_smoke_and_error_paths() {
    assert_eq!(
        parse_cli_args(Vec::<String>::new()).unwrap(),
        CliAction::Help
    );
    assert_eq!(
        parse_cli_args(["--version".to_owned()]).unwrap(),
        CliAction::Version
    );
    assert_eq!(
        parse_cli_args(["-V".to_owned()]).unwrap(),
        CliAction::Version
    );
    assert_eq!(
        parse_cli_args(["--help".to_owned()]).unwrap(),
        CliAction::Help
    );

    let smoke = parse_cli_args([
        "--headless-smoke".to_owned(),
        "--out-dir=/tmp/ola-d".to_owned(),
        "--wf=m0".to_owned(),
        "--soak-blocks=256".to_owned(),
    ])
    .unwrap();
    assert_eq!(
        smoke,
        CliAction::HeadlessSmoke {
            out_dir: PathBuf::from("/tmp/ola-d"),
            scope: WorkflowScope::M0,
            soak_blocks: 256,
        }
    );

    let all = parse_cli_args(["--headless-smoke".to_owned()]).unwrap();
    match all {
        CliAction::HeadlessSmoke {
            out_dir,
            scope,
            soak_blocks,
        } => {
            assert!(out_dir.ends_with("sp16live-sim-m1"));
            assert_eq!(scope, WorkflowScope::All);
            assert_eq!(soak_blocks, DEFAULT_SOAK_BLOCKS);
        }
        _ => panic!("expected headless smoke"),
    }

    // parse_soak_blocks bounds
    assert_eq!(parse_soak_blocks("1").unwrap(), 1);
    assert!(parse_soak_blocks("0").is_err());
    assert!(parse_soak_blocks("notnum").is_err());
    assert!(parse_soak_blocks("100001").is_err());

    // invalid args
    assert!(parse_cli_args(["--nope".to_owned()]).is_err());
    assert!(parse_cli_args(["--headless-smoke".to_owned(), "--wf=bad".to_owned()]).is_err());
    assert!(parse_cli_args([
        "--headless-smoke".to_owned(),
        "--soak-blocks".to_owned(),
        "0".to_owned()
    ])
    .is_err());
    assert!(parse_cli_args(["--out-dir".to_owned()]).is_err());
    assert!(parse_cli_args(["--render-parity-suite".to_owned()]).is_err());

    // render parity suite parse
    let p = parse_cli_args(["--render-parity-suite".to_owned(), "/tmp/parity".to_owned()]).unwrap();
    assert_eq!(
        p,
        CliAction::RenderParitySuite {
            out_dir: PathBuf::from("/tmp/parity")
        }
    );
}

#[test]
fn workflow_scope_parsing_and_labels() {
    assert_eq!(WorkflowScope::parse("all"), Some(WorkflowScope::All));
    assert_eq!(WorkflowScope::parse("m0"), Some(WorkflowScope::M0));
    assert_eq!(WorkflowScope::parse("m1"), Some(WorkflowScope::M1));
    assert_eq!(WorkflowScope::parse("m2"), Some(WorkflowScope::M2));
    assert_eq!(WorkflowScope::parse("m3"), Some(WorkflowScope::M3));
    assert_eq!(WorkflowScope::parse("w3"), Some(WorkflowScope::W3));
    assert_eq!(WorkflowScope::parse("zzz"), None);
    assert_eq!(WorkflowScope::All.as_str(), "all");
    assert_eq!(WorkflowScope::M0.as_str(), "m0");
    assert_eq!(WorkflowScope::M1.as_str(), "m1");
    assert_eq!(WorkflowScope::M2.as_str(), "m2");
    assert_eq!(WorkflowScope::M3.as_str(), "m3");
    assert_eq!(WorkflowScope::W3.as_str(), "w3");
    assert_eq!(WorkflowScope::All.label(), "WF-01..WF-22");
    assert_eq!(WorkflowScope::M0.label(), "WF-01..WF-03");
    assert_eq!(WorkflowScope::M1.label(), "WF-04..WF-12");
    assert_eq!(WorkflowScope::M2.label(), "WF-13..WF-17");
    assert_eq!(WorkflowScope::M3.label(), "WF-18");
    assert_eq!(WorkflowScope::W3.label(), "WF-19..WF-22");
    assert!(WorkflowScope::All.includes_m0());
    assert!(WorkflowScope::All.includes_m1());
    assert!(WorkflowScope::All.includes_m2());
    assert!(WorkflowScope::All.includes_m3());
    assert!(WorkflowScope::All.includes_w3());
    assert!(WorkflowScope::M0.includes_m0());
    assert!(WorkflowScope::M1.includes_m1());
    assert!(WorkflowScope::M2.includes_m2());
    assert!(WorkflowScope::M3.includes_m3());
    assert!(WorkflowScope::W3.includes_w3());
    assert!(!WorkflowScope::M0.includes_m1());
    assert!(!WorkflowScope::M0.includes_m2());
    assert!(!WorkflowScope::M0.includes_m3());
    assert!(!WorkflowScope::M0.includes_w3());
    assert!(!WorkflowScope::M1.includes_m0());
    assert!(!WorkflowScope::M1.includes_m2());
    assert!(!WorkflowScope::M1.includes_m3());
    assert!(!WorkflowScope::M1.includes_w3());
    assert!(!WorkflowScope::M2.includes_m0());
    assert!(!WorkflowScope::M2.includes_m1());
    assert!(!WorkflowScope::M2.includes_m3());
    assert!(!WorkflowScope::M2.includes_w3());
    assert!(!WorkflowScope::M3.includes_m0());
    assert!(!WorkflowScope::M3.includes_m1());
    assert!(!WorkflowScope::M3.includes_m2());
    assert!(!WorkflowScope::M3.includes_w3());
    assert!(!WorkflowScope::W3.includes_m0());
    assert!(!WorkflowScope::W3.includes_m1());
    assert!(!WorkflowScope::W3.includes_m2());
    assert!(!WorkflowScope::W3.includes_m3());
}

#[test]
fn wav_encode_verify_and_edge_cases() {
    // basic round trip
    let mut samples = Vec::with_capacity(256);
    for i in 0..128 {
        let t = i as f32 / 128.0;
        samples.push((t * std::f32::consts::TAU).sin() * 0.5);
        samples.push(-(t * std::f32::consts::TAU).sin() * 0.5);
    }
    let (bytes, stats) = encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &samples).unwrap();
    assert_eq!(stats.frames, 128);
    assert_eq!(stats.non_finite_scrubbed, 0);
    assert!(stats.peak_abs > 0.4);
    assert!(stats.rms > 0.1);
    let verified = verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, 128).unwrap();
    assert_eq!(verified.frames, 128);
    assert!(verified.peak_abs > 0.4);

    // sanitize NaN/Inf/subnormal and clamp
    let weird = vec![
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        -2.0,
        2.0,
    ];
    let (bytes2, stats2) = encode_wav_stereo_f32(48_000, &weird).unwrap();
    assert_eq!(stats2.frames, 3);
    assert_eq!(stats2.non_finite_scrubbed, 3);
    let v2 = verify_wav_stereo_pcm16(&bytes2, 48_000, 3).unwrap();
    assert!(v2.peak_abs <= 1.0);
    // first 4 samples scrubbed to zero
    for idx in 0..4 {
        let off = 44 + idx * 2;
        let pcm = i16::from_le_bytes([bytes2[off], bytes2[off + 1]]);
        assert_eq!(pcm, 0);
    }

    // error paths
    assert!(encode_wav_stereo_f32(0, &[0.0, 0.0]).is_err());
    assert!(encode_wav_stereo_f32(44_100, &[]).is_err());
    assert!(encode_wav_stereo_f32(44_100, &[0.0]).is_err()); // odd
    assert!(verify_wav_stereo_pcm16(&[0u8; 10], 44_100, 1).is_err());

    // write/read round trip
    let dir = temp_dir("wav");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.wav");
    let st = write_wav_stereo_f32(&path, WAV_SAMPLE_RATE_HZ, &samples).unwrap();
    assert_eq!(st.frames, 128);
    let on_disk = fs::read(&path).unwrap();
    let st2 = verify_wav_stereo_pcm16(&on_disk, WAV_SAMPLE_RATE_HZ, 128).unwrap();
    assert!(st2.rms > 0.1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn smoke_m0_generates_pngs_wav_and_report() {
    let dir = temp_dir("m0");
    let rep = run_headless_smoke_with_scope(&dir, WorkflowScope::M0).unwrap();
    assert_eq!(rep.scope, WorkflowScope::M0);
    assert_eq!(rep.png_files.len(), REQUIRED_SCREEN_PNGS.len());
    assert_eq!(rep.wav_artifacts.len(), 1);
    assert!(rep.report_json_path.is_file());
    assert!(rep.wav_path.is_file());
    assert!(rep.wav_stats.frames > 0);
    // verify a generated png is a real 800x480 png
    let home = fs::read(dir.join("home.png")).unwrap();
    assert_eq!(&home[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    let w = u32::from_be_bytes([home[16], home[17], home[18], home[19]]);
    let h = u32::from_be_bytes([home[20], home[21], home[22], home[23]]);
    assert_eq!((w, h), (800, 480));
    // verify wav on disk
    let wav_bytes = fs::read(&rep.wav_path).unwrap();
    let v = verify_wav_stereo_pcm16(&wav_bytes, WAV_SAMPLE_RATE_HZ, rep.wav_stats.frames).unwrap();
    assert!(v.rms > 0.0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m1_m2_m3_w3_runners_and_report_writer() {
    // M1
    let dir_m1 = temp_dir("m1");
    fs::create_dir_all(&dir_m1).unwrap();
    let mut captured: Vec<(String, Vec<u8>)> = Vec::new();
    let m1 = run_m1_workflows(&dir_m1, &mut captured).unwrap();
    assert_eq!(m1.workflows.len(), 9);
    assert_eq!(m1.wav_artifacts.len(), REQUIRED_M1_WAVS.len());
    assert!(m1.bundle_path.is_dir());
    assert!(captured.len() >= REQUIRED_M1_PNGS.len());
    // write report json
    let png_names: Vec<String> = captured.iter().map(|(n, _)| n.clone()).collect();
    let report = write_w2g_report_json(
        &dir_m1,
        WorkflowScope::M1,
        &m1.workflows,
        &png_names,
        &m1.wav_artifacts,
        None,
        Some(&m1.bundle_path),
    )
    .unwrap();
    let report_text = fs::read_to_string(&report).unwrap();
    assert!(report_text.contains("\"scope\": \"m1\""));
    assert!(report_text.contains("\"status\": \"PASS\""));
    let _ = fs::remove_dir_all(&dir_m1);

    // M2
    let dir_m2 = temp_dir("m2");
    fs::create_dir_all(&dir_m2).unwrap();
    let mut captured2: Vec<(String, Vec<u8>)> = Vec::new();
    let m2 = run_m2_workflows(&dir_m2, &mut captured2).unwrap();
    assert_eq!(m2.workflows.len(), 5);
    assert_eq!(m2.wav_artifacts.len(), REQUIRED_M2_WAVS.len());
    assert!(captured2.len() >= REQUIRED_M2_PNGS.len());
    let _ = fs::remove_dir_all(&dir_m2);

    // M3 (small soak)
    let dir_m3 = temp_dir("m3");
    fs::create_dir_all(&dir_m3).unwrap();
    let mut captured3: Vec<(String, Vec<u8>)> = Vec::new();
    let m3 = run_m3_workflows(&dir_m3, 64, &mut captured3).unwrap();
    assert_eq!(m3.workflows.len(), 1);
    assert_eq!(m3.wav_artifacts.len(), REQUIRED_M3_WAVS.len());
    assert_eq!(m3.soak_blocks, 64);
    assert!(m3.rss_bytes > 0);
    assert!(m3.prj_dir.is_dir());
    assert!(captured3.len() >= REQUIRED_M3_PNGS.len());
    let _ = fs::remove_dir_all(&dir_m3);

    // W3
    let dir_w3 = temp_dir("w3");
    fs::create_dir_all(&dir_w3).unwrap();
    let mut captured4: Vec<(String, Vec<u8>)> = Vec::new();
    let w3 = run_w3_workflows(&dir_w3, &mut captured4).unwrap();
    assert_eq!(w3.workflows.len(), 4);
    assert_eq!(w3.wav_artifacts.len(), REQUIRED_W3_WAVS.len());
    assert!(captured4.len() >= REQUIRED_W3_PNGS.len());
    let _ = fs::remove_dir_all(&dir_w3);
}

#[test]
fn run_headless_smoke_with_options_m3_small_soak() {
    let dir = temp_dir("m3smoke");
    let rep = run_headless_smoke_with_options(&dir, WorkflowScope::M3, 64).unwrap();
    assert_eq!(rep.scope, WorkflowScope::M3);
    assert_eq!(rep.soak_blocks, Some(64));
    assert_eq!(rep.png_files.len(), REQUIRED_M3_PNGS.len());
    assert_eq!(rep.wav_artifacts.len(), REQUIRED_M3_WAVS.len());
    assert!(rep.report_json_path.is_file());
    assert!(rep.prj_dir.as_ref().is_some_and(|p| p.is_dir()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn default_out_dir_is_stable() {
    let p = default_out_dir();
    assert!(p.ends_with("sp16live-sim-m1"));
}

#[test]
fn smoke_all_workflows_wf01_to_wf22_runs_end_to_end() {
    let dir = temp_dir("all_wf01_wf22");
    let rep = run_headless_smoke_with_options(&dir, WorkflowScope::All, 64).unwrap();

    assert_eq!(rep.scope, WorkflowScope::All);
    assert_eq!(rep.workflows.len(), 22);
    assert!(rep.workflows.iter().all(|wf| !wf.id.is_empty()));
    let expected_ids: [&str; 22] = [
        "WF-01", "WF-02", "WF-03", "WF-04", "WF-05", "WF-06", "WF-07", "WF-08", "WF-09", "WF-10",
        "WF-11", "WF-12", "WF-13", "WF-14", "WF-15", "WF-16", "WF-17", "WF-18", "WF-19", "WF-20",
        "WF-21", "WF-22",
    ];
    let got_ids: Vec<&str> = rep.workflows.iter().map(|wf| wf.id).collect();
    assert_eq!(got_ids, expected_ids);

    assert!(rep.report_json_path.is_file());
    let report = fs::read_to_string(&rep.report_json_path).unwrap();
    assert!(report.contains("\"schema_version\": 1"));
    assert!(report.contains("\"scope\": \"all\""));
    assert!(report.contains("\"workflow_range\": \"WF-01..WF-22\""));
    assert!(report.contains("\"status\": \"PASS\""));
    assert!(report.contains("\"passed_workflows\": 22"));
    assert!(report.contains("\"total_workflows\": 22"));
    assert!(!report.trim().is_empty());

    assert!(!rep.png_files.is_empty());
    for name in &rep.png_files {
        let p = dir.join(name);
        assert!(p.is_file(), "missing png {}", name);
        let meta = fs::metadata(&p).unwrap();
        assert!(meta.len() > 0, "empty png {}", name);
    }

    assert!(!rep.wav_artifacts.is_empty());
    for wav in &rep.wav_artifacts {
        assert!(wav.path.is_file(), "missing wav {}", wav.filename);
        let meta = fs::metadata(&wav.path).unwrap();
        assert!(meta.len() > 0, "empty wav {}", wav.filename);
        assert_eq!(wav.stats.non_finite_scrubbed, 0);
        assert!(wav.stats.frames > 0);
    }

    // primary wav convenience fields
    assert!(rep.wav_path.is_file());
    assert!(fs::metadata(&rep.wav_path).unwrap().len() > 0);

    // scope-specific outputs present
    assert!(rep.config_path.as_ref().is_some_and(|p| p.is_file()));
    assert!(rep.bundle_path.as_ref().is_some_and(|p| p.is_dir()));
    assert!(rep.prj_dir.as_ref().is_some_and(|p| p.is_dir()));
    assert_eq!(rep.soak_blocks, Some(64));
    assert!(rep.rss_bytes.unwrap_or(0) > 0);

    fs::remove_dir_all(&dir).unwrap();
    assert!(!dir.exists());
}

#[test]
fn smoke_render_parity_suite_generates_all_screens_and_popups() {
    let dir = temp_dir("parity_suite");
    let rep = crate::smoke::render_parity_suite(&dir).unwrap();
    assert!(
        rep.png_files.len() >= 15,
        "expected >= 15 parity pngs, got {}",
        rep.png_files.len()
    );
    for name in &rep.png_files {
        let p = dir.join(name);
        assert!(p.is_file(), "missing parity png {name}");
        let bytes = fs::read(&p).unwrap();
        crate::smoke::verify_png_bytes(&bytes, name).unwrap();
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn smoke_helpers_and_cli_parsing_edge_cases() {
    assert!(!crate::smoke::default_out_dir().as_os_str().is_empty());

    // verify_png_bytes error paths
    assert!(crate::smoke::verify_png_bytes(b"short", "short").is_err());
    let mut bad_sig = vec![0u8; 64];
    bad_sig[0..8].copy_from_slice(b"NOTAPNG!");
    assert!(crate::smoke::verify_png_bytes(&bad_sig, "bad_sig").is_err());
    let mut wrong_dims = vec![0u8; 64];
    wrong_dims[0..8].copy_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    wrong_dims[16..20].copy_from_slice(&100u32.to_be_bytes());
    wrong_dims[20..24].copy_from_slice(&100u32.to_be_bytes());
    assert!(crate::smoke::verify_png_bytes(&wrong_dims, "wrong_dims").is_err());

    // parse_soak_blocks valid & error
    assert_eq!(crate::parse_soak_blocks("64"), Ok(64));
    assert!(crate::parse_soak_blocks("0").is_err());
    assert!(crate::parse_soak_blocks("abc").is_err());

    // parse_cli_args variants & errors (args after argv[0])
    let s = |xs: &[&str]| xs.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
    assert!(crate::parse_cli_args(s(&["--help"])).is_ok());
    assert!(crate::parse_cli_args(s(&["--version"])).is_ok());
    assert!(crate::parse_cli_args(s(&["--render-parity-suite", "/tmp/p"])).is_ok());
    assert!(crate::parse_cli_args(s(&["--render-parity-suite=/tmp/p"])).is_ok());
    assert!(crate::parse_cli_args(s(&["--render-parity-suite"])).is_err());
    assert!(crate::parse_cli_args(s(&[
        "--headless-smoke",
        "--wf",
        "all",
        "--soak-blocks",
        "64",
        "--out-dir",
        "/tmp/s",
    ]))
    .is_ok());
    assert!(crate::parse_cli_args(s(&["--unknown-flag"])).is_err());
    assert!(crate::parse_cli_args(s(&["--wf", "invalid_scope"])).is_err());
    crate::print_usage();
}

#[test]
fn ola_d_sim_invariants_and_nav_coverage() {
    use sp16_core::{ScreenId, TouchPoint};
    use sp16_model::AppModel;
    use sp16_ui::{update, view, RenderPlan, UiMsg};

    // verify_plan_invariants: ok case on a fresh Home plan.
    let mut model = AppModel::new();
    let plan = view(&model.snapshot());
    assert!(crate::smoke::verify_plan_invariants(&plan, true).is_ok());

    // error cases: empty hit targets, bad dimmer, header expectation mismatch.
    let mut bad = plan.clone();
    bad.hit_targets.clear();
    assert!(crate::smoke::verify_plan_invariants(&bad, true).is_err());

    let mut bad2 = plan.clone();
    bad2.lamp_frame.dimmer = 0;
    assert!(crate::smoke::verify_plan_invariants(&bad2, true).is_err());

    let bad3 = plan.clone();
    assert!(crate::smoke::verify_plan_invariants(&bad3, false).is_err());

    // find_nav_target across all nav tabs (replica of smoke::run_wf03 helper).
    fn find_nav_target(plan: &RenderPlan, screen: ScreenId) -> Option<TouchPoint> {
        let expected = UiMsg::NavScreen(screen);
        plan.hit_targets
            .iter()
            .chain(plan.compact_hit_targets.iter())
            .find(|t| t.action == expected)
            .map(|t| {
                let cx = (t.rect.x + (t.rect.w as i16) / 2).max(0) as u16;
                let cy = (t.rect.y + (t.rect.h as i16) / 2).max(0) as u16;
                TouchPoint::new_clamped(cx, cy)
            })
    }
    for screen in [
        ScreenId::Home,
        ScreenId::Mixer,
        ScreenId::FxBuses,
        ScreenId::Arranger,
        ScreenId::Utility,
        ScreenId::TrackView,
        ScreenId::Sequencer,
        ScreenId::Sampling,
    ] {
        let _ = update(&mut model, UiMsg::NavScreen(screen));
        let p = view(&model.snapshot());
        let _ = find_nav_target(&p, screen);
    }

    // Exercise run_wf02/run_wf03 edges via the M0 headless smoke scope.
    let dir = temp_dir("ola_d_nav");
    fs::create_dir_all(&dir).unwrap();
    let rep = crate::run_headless_smoke_with_scope(&dir, crate::WorkflowScope::M0).unwrap();
    assert!(!rep.png_files.is_empty());
    let _ = fs::remove_dir_all(&dir);

    // Exercise m3 verify_storage_lease_fsm + short 4-block run_16rack_soak.
    let dir2 = temp_dir("ola_d_m3");
    fs::create_dir_all(&dir2).unwrap();
    let rep3 = crate::run_headless_smoke_with_options(&dir2, crate::WorkflowScope::M3, 4).unwrap();
    assert_eq!(rep3.soak_blocks, Some(4));
    let _ = fs::remove_dir_all(&dir2);
}

#[test]
fn ola_d_sim_m1_m2_m3_w3_and_smoke_error_edges_coverage() -> Result<(), String> {
    use sp16_audio::commands::RtTelemetry;
    use sp16_audio::router::BlockOutput;
    use sp16_core::ScreenId;
    use sp16_model::AppModel;
    use sp16_ui::{view, UiMsg};

    assert!(crate::m1::is_strictly_clean_f32(0.0));
    assert!(crate::m1::is_strictly_clean_f32(1.0));
    assert!(!crate::m1::is_strictly_clean_f32(f32::NAN));
    assert!(!crate::m1::is_strictly_clean_f32(f32::INFINITY));
    assert!(!crate::m1::is_strictly_clean_f32(f32::from_bits(1)));

    let mut block = BlockOutput::silent();
    assert!(crate::m1::check_block_output_clean(&block, "silent").is_ok());
    block.main_l[0] = f32::NAN;
    assert!(crate::m1::check_block_output_clean(&block, "nan").is_err());

    let sine = crate::m1::make_sine_sample(440.0, 64, 0.5, 8);
    assert_eq!(sine.len(), 64);
    assert!(sine.iter().all(|v| v.is_finite()));

    let mut dst = Vec::with_capacity(128);
    let silent = BlockOutput::silent();
    crate::m1::append_block_main_stereo(&silent, &mut dst);
    assert_eq!(dst.len(), 128);

    let model = AppModel::new();
    let plan = view(&model.snapshot());
    let _ = crate::m1::plan_contains_text(&plan, "SP16");
    let _ = crate::m1::find_hit_center(&plan, UiMsg::NavScreen(ScreenId::Home), "home");

    let rt = RtTelemetry::default();
    let snap = crate::m1::telemetry_from_rt(&rt);
    assert_eq!(snap.dsp_load_pct, 0);

    let dir = temp_dir("m1helpers");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mono = crate::m1::make_sine_sample(440.0, 256, 0.5, 16);
    let mut interleaved = Vec::with_capacity(mono.len() * 2);
    for &s in &mono {
        interleaved.push(s);
        interleaved.push(s);
    }
    let art = crate::m1::write_and_verify_wav(&dir, "helper.wav", &interleaved, 0.1)?;
    assert_eq!(art.filename, "helper.wav");
    assert!(art.path.is_file());

    let cdir = temp_dir("cleanup");
    std::fs::create_dir_all(&cdir).map_err(|e| e.to_string())?;
    std::fs::write(cdir.join("bundle"), b"x").map_err(|e| e.to_string())?;
    std::fs::write(cdir.join("bundle.wav"), b"x").map_err(|e| e.to_string())?;
    std::fs::create_dir_all(cdir.join("bundle.dir")).map_err(|e| e.to_string())?;
    crate::m1::cleanup_bundle_artifacts(&cdir, "bundle");
    assert!(!cdir.join("bundle").exists());
    assert!(!cdir.join("bundle.wav").exists());
    assert!(!cdir.join("bundle.dir").exists());

    let workflows: Vec<crate::WorkflowRecord> = Vec::new();
    let pngs: Vec<String> = Vec::new();
    let wavs: Vec<crate::WavArtifactReport> = Vec::new();
    let report = crate::m1::write_w2g_report_json(
        &dir,
        crate::WorkflowScope::M1,
        &workflows,
        &pngs,
        &wavs,
        None,
        None,
    )?;
    assert!(report.is_file());
    let text = std::fs::read_to_string(&report).map_err(|e| e.to_string())?;
    assert!(text.contains("\"status\": \"PASS\""));

    let _ = std::fs::remove_dir_all(&cdir);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(crate::encode_wav_stereo_f32(0, &[0.0, 0.0]).is_err());
    assert!(crate::encode_wav_stereo_f32(44_100, &[]).is_err());
    assert!(crate::encode_wav_stereo_f32(44_100, &[0.0]).is_err());
    assert!(crate::encode_wav_stereo_f32(u32::MAX, &[0.0, 0.0]).is_err());
    assert!(crate::verify_wav_stereo_pcm16(&[0u8; 10], 44_100, 1).is_err());

    let bad_parent = temp_dir("wavbad");
    std::fs::write(&bad_parent, b"x").map_err(|e| e.to_string())?;
    let bad_path = bad_parent.join("out.wav");
    assert!(crate::write_wav_stereo_f32(&bad_path, 44_100, &[0.0, 0.0]).is_err());
    let _ = std::fs::remove_file(&bad_parent);

    assert!(crate::smoke::verify_png_bytes(b"short", "short").is_err());
    let mut bad_sig = vec![0u8; 64];
    bad_sig[0..8].copy_from_slice(b"NOTAPNG!");
    assert!(crate::smoke::verify_png_bytes(&bad_sig, "bad_sig").is_err());

    let mut plan2 = plan.clone();
    plan2.hit_targets.clear();
    assert!(crate::smoke::verify_plan_invariants(&plan2, true).is_err());
    let mut plan3 = plan.clone();
    plan3.lamp_frame.dimmer = 0;
    assert!(crate::smoke::verify_plan_invariants(&plan3, true).is_err());
    assert!(crate::smoke::verify_plan_invariants(&plan, false).is_err());

    assert!(!crate::smoke::default_out_dir().as_os_str().is_empty());

    assert!(crate::parse_cli_args(vec!["--nope".to_owned()]).is_err());
    assert!(
        crate::parse_cli_args(vec!["--headless-smoke".to_owned(), "--wf=bad".to_owned()]).is_err()
    );
    assert!(crate::parse_cli_args(vec!["--out-dir".to_owned()]).is_err());
    assert!(crate::parse_cli_args(vec!["--render-parity-suite".to_owned()]).is_err());
    assert!(crate::parse_soak_blocks("0").is_err());
    assert!(crate::parse_soak_blocks("abc").is_err());
    crate::print_usage();

    assert_eq!(crate::REQUIRED_M2_PNGS.len(), 7);
    assert_eq!(crate::REQUIRED_M2_WAVS.len(), 3);
    assert_eq!(crate::REQUIRED_M3_PNGS.len(), 2);
    assert_eq!(crate::REQUIRED_M3_WAVS.len(), 1);
    assert_eq!(crate::REQUIRED_W3_PNGS.len(), 8);
    assert_eq!(crate::REQUIRED_W3_WAVS.len(), 2);
    assert_eq!(crate::WorkflowScope::M2.as_str(), "m2");
    assert_eq!(crate::WorkflowScope::M3.as_str(), "m3");
    assert_eq!(crate::WorkflowScope::W3.as_str(), "w3");
    assert!(crate::WorkflowScope::M2.includes_m2());
    assert!(crate::WorkflowScope::M3.includes_m3());
    assert!(crate::WorkflowScope::W3.includes_w3());

    Ok(())
}

#[test]
fn ola_d_sim_m1_m2_m3_w3_full_runner_coverage() -> Result<(), String> {
    let dir_m1 = temp_dir("full_m1");
    let dir_m2 = temp_dir("full_m2");
    let dir_m3 = temp_dir("full_m3");
    let dir_w3 = temp_dir("full_w3");
    for d in [&dir_m1, &dir_m2, &dir_m3, &dir_w3] {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }

    let (j1, j2, j3, j4) = std::thread::scope(|s| {
        let h1 = s.spawn(|| {
            let mut captured = Vec::new();
            let res = run_m1_workflows(&dir_m1, &mut captured);
            (res, captured)
        });
        let h2 = s.spawn(|| {
            let mut captured = Vec::new();
            let res = run_m2_workflows(&dir_m2, &mut captured);
            (res, captured)
        });
        let h3 = s.spawn(|| {
            let mut captured = Vec::new();
            let res = run_m3_workflows(&dir_m3, 1, &mut captured);
            (res, captured)
        });
        let h4 = s.spawn(|| {
            let mut captured = Vec::new();
            let res = run_w3_workflows(&dir_w3, &mut captured);
            (res, captured)
        });
        (h1.join(), h2.join(), h3.join(), h4.join())
    });

    let (r1, captured1) = j1.map_err(|_| "m1 thread panicked".to_owned())?;
    let m1 = r1?;
    let (r2, captured2) = j2.map_err(|_| "m2 thread panicked".to_owned())?;
    let m2 = r2?;
    let (r3, captured3) = j3.map_err(|_| "m3 thread panicked".to_owned())?;
    let m3 = r3?;
    let (r4, captured4) = j4.map_err(|_| "w3 thread panicked".to_owned())?;
    let w3 = r4?;

    if m1.workflows.len() != 9 {
        return Err(format!("M1 workflow count {}", m1.workflows.len()));
    }
    if m1.wav_artifacts.len() != REQUIRED_M1_WAVS.len()
        || !m1.bundle_path.is_dir()
        || captured1.len() < REQUIRED_M1_PNGS.len()
    {
        return Err("M1 runner assertions".to_owned());
    }
    if m2.workflows.len() != 5
        || m2.wav_artifacts.len() != REQUIRED_M2_WAVS.len()
        || captured2.len() < REQUIRED_M2_PNGS.len()
    {
        return Err("M2 runner assertions".to_owned());
    }
    if m3.workflows.len() != 1
        || m3.wav_artifacts.len() != REQUIRED_M3_WAVS.len()
        || m3.soak_blocks != 1
        || m3.rss_bytes == 0
        || !m3.prj_dir.is_dir()
        || captured3.len() < REQUIRED_M3_PNGS.len()
    {
        return Err("M3 runner assertions".to_owned());
    }
    if w3.workflows.len() != 4
        || w3.wav_artifacts.len() != REQUIRED_W3_WAVS.len()
        || captured4.len() < REQUIRED_W3_PNGS.len()
    {
        return Err("W3 runner assertions".to_owned());
    }

    // Report writer branches.
    let png_names1: Vec<String> = captured1.iter().map(|(n, _)| n.clone()).collect();
    let report1 = write_w2g_report_json(
        &dir_m1,
        WorkflowScope::M1,
        &m1.workflows,
        &png_names1,
        &m1.wav_artifacts,
        None,
        Some(&m1.bundle_path),
    )?;
    if !report1.is_file() {
        return Err("M1 report missing".to_owned());
    }
    let cfg_path = dir_m1.join("cfg.json");
    fs::write(&cfg_path, b"{}").map_err(|e| e.to_string())?;
    let _ = write_w2g_report_json(
        &dir_m1,
        WorkflowScope::M2,
        &m1.workflows,
        &png_names1,
        &m1.wav_artifacts,
        Some(&cfg_path),
        None,
    )?;
    if !dir_m1.join("w2g-m2-report.json").is_file() {
        return Err("M1->M2 report missing".to_owned());
    }
    let _ = fs::remove_file(&cfg_path);

    let png_names4: Vec<String> = captured4.iter().map(|(n, _)| n.clone()).collect();
    let _ = write_w2g_report_json(
        &dir_w3,
        WorkflowScope::W3,
        &w3.workflows,
        &png_names4,
        &w3.wav_artifacts,
        None,
        None,
    )?;
    let _ = write_w2g_report_json(
        &dir_w3,
        WorkflowScope::M3,
        &w3.workflows,
        &png_names4,
        &w3.wav_artifacts,
        None,
        None,
    )?;
    if !dir_w3.join("w2g-v1-report.json").is_file() {
        return Err("W3->M3 report missing".to_owned());
    }

    // Helper branches.
    let missing_parent = temp_dir("missing_parent").join("child");
    crate::m1::cleanup_bundle_artifacts(&missing_parent, "x");
    if crate::m1::is_strictly_clean_f32(f32::NAN)
        || crate::m1::is_strictly_clean_f32(f32::INFINITY)
        || crate::m1::is_strictly_clean_f32(f32::from_bits(0x0000_0001))
    {
        return Err("is_strictly_clean_f32 reject branch".to_owned());
    }
    if !crate::m1::is_strictly_clean_f32(1.0) {
        return Err("is_strictly_clean_f32 accept branch".to_owned());
    }

    let bad_dir = temp_dir("bad_dir");
    fs::write(&bad_dir, b"x").map_err(|e| e.to_string())?;
    let bad_report = write_w2g_report_json(&bad_dir, WorkflowScope::M1, &[], &[], &[], None, None);
    if bad_report.is_ok() {
        return Err("expected report write error".to_owned());
    }
    let _ = fs::remove_file(&bad_dir);

    for d in [&dir_m1, &dir_m2, &dir_m3, &dir_w3] {
        let _ = fs::remove_dir_all(d);
    }

    Ok(())
}

#[test]
fn ola_d_sim_cli_parsing_comprehensive() {
    let s = |xs: &[&str]| xs.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();

    assert!(crate::parse_cli_args(s(&["--version", "x"])).is_err());
    assert!(crate::parse_cli_args(s(&["-V", "x"])).is_err());
    assert!(crate::parse_cli_args(s(&["--help", "x"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--out-dir="])).is_err());
    assert!(crate::parse_cli_args(s(&["--render-parity-suite="])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--out-dir"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--wf"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--soak-blocks"])).is_err());
    assert!(
        crate::parse_cli_args(s(&["--headless-smoke", "--render-parity-suite", "/tmp/x"])).is_err()
    );
    assert!(crate::parse_cli_args(s(&["--foo"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--wf=zzz"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--soak-blocks=0"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--soak-blocks=abc"])).is_err());
    assert!(crate::parse_cli_args(s(&["--headless-smoke", "--soak-blocks=100001"])).is_err());
    assert!(crate::parse_cli_args(s(&["--render-parity-suite", "--out-dir"])).is_err());

    let ok = crate::parse_cli_args(s(&["--render-parity-suite", "/tmp/pos"])).unwrap();
    assert_eq!(
        ok,
        CliAction::RenderParitySuite {
            out_dir: PathBuf::from("/tmp/pos")
        }
    );

    let ok2 = crate::parse_cli_args(s(&["--headless-smoke"])).unwrap();
    match ok2 {
        CliAction::HeadlessSmoke {
            out_dir,
            scope,
            soak_blocks,
        } => {
            assert!(out_dir.ends_with("sp16live-sim-m1"));
            assert_eq!(scope, WorkflowScope::All);
            assert_eq!(soak_blocks, DEFAULT_SOAK_BLOCKS);
        }
        _ => panic!("expected headless smoke"),
    }

    let ok3 = crate::parse_cli_args(s(&["--headless-smoke", "--wf", "m3", "--soak-blocks", "5"]))
        .unwrap();
    match ok3 {
        CliAction::HeadlessSmoke {
            scope, soak_blocks, ..
        } => {
            assert_eq!(scope, WorkflowScope::M3);
            assert_eq!(soak_blocks, 5);
        }
        _ => panic!("expected headless smoke"),
    }

    let ok4 = crate::parse_cli_args(s(&["--headless-smoke", "--out-dir", "/tmp/od"])).unwrap();
    match ok4 {
        CliAction::HeadlessSmoke { out_dir, .. } => {
            assert_eq!(out_dir, PathBuf::from("/tmp/od"));
        }
        _ => panic!("expected headless smoke"),
    }

    crate::print_usage();
}

#[test]
fn ola_d_sim_wav_verify_error_paths() {
    assert!(crate::encode_wav_stereo_f32(0, &[0.0, 0.0]).is_err());
    assert!(crate::encode_wav_stereo_f32(44_100, &[]).is_err());
    assert!(crate::encode_wav_stereo_f32(44_100, &[0.0]).is_err());
    assert!(crate::verify_wav_stereo_pcm16(&[0u8; 10], 44_100, 1).is_err());

    let samples = vec![0.1f32, -0.1f32, 0.2, -0.2];
    let (bytes, _) = crate::encode_wav_stereo_f32(44_100, &samples).unwrap();

    let mut b = bytes.clone();
    b[0..4].copy_from_slice(b"RIFX");
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[4..8].copy_from_slice(&0u32.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[8..12].copy_from_slice(b"AVI ");
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[12..16].copy_from_slice(b"data");
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[16..20].copy_from_slice(&18u32.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[20..22].copy_from_slice(&2u16.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[22..24].copy_from_slice(&1u16.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[24..28].copy_from_slice(&48_000u32.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[28..32].copy_from_slice(&0u32.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[32..34].copy_from_slice(&2u16.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[34..36].copy_from_slice(&8u16.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[36..40].copy_from_slice(b"fmt ");
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    let mut b = bytes.clone();
    b[40..44].copy_from_slice(&0u32.to_le_bytes());
    assert!(crate::verify_wav_stereo_pcm16(&b, 44_100, 2).is_err());

    assert!(crate::verify_wav_stereo_pcm16(&bytes, 44_100, usize::MAX / 2).is_err());

    let dir = temp_dir("wavparent");
    fs::write(&dir, b"x").unwrap();
    let bad_path = dir.join("out.wav");
    assert!(crate::write_wav_stereo_f32(&bad_path, 44_100, &[0.0, 0.0]).is_err());
    let _ = fs::remove_file(&dir);
}

#[test]
fn ola_d_sim_render_and_capture_png_checked_coverage() {
    use sp16_model::AppModel;
    use sp16_ui::view;

    let model = AppModel::new();
    let plan = view(&model.snapshot());
    let dir = temp_dir("rcpc");
    fs::create_dir_all(&dir).unwrap();
    let mut captured = Vec::new();
    let res =
        crate::m1::render_and_capture_png_checked(&plan, &dir, "home.png", true, &mut captured);
    assert!(res.is_ok(), "{:?}", res.err());
    assert!(dir.join("home.png").is_file());
    assert_eq!(captured.len(), 1);

    let mut bad = plan.clone();
    bad.hit_targets.clear();
    let mut captured2 = Vec::new();
    assert!(
        crate::m1::render_and_capture_png_checked(&bad, &dir, "bad.png", true, &mut captured2)
            .is_err()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ola_d_sim_m1_helpers_extra_coverage() {
    use sp16_audio::router::BlockOutput;
    use sp16_core::ScreenId;
    use sp16_model::AppModel;
    use sp16_ui::{view, UiMsg};

    let rt = sp16_audio::commands::RtTelemetry::default();
    let snap = crate::m1::telemetry_from_rt(&rt);
    assert_eq!(snap.dsp_load_pct, 0);

    let sine = crate::m1::make_sine_sample(440.0, 64, 0.5, 8);
    assert_eq!(sine.len(), 64);
    assert!(sine.iter().all(|v| v.is_finite()));

    let block = BlockOutput::silent();
    assert!(crate::m1::check_block_output_clean(&block, "ctx").is_ok());
    let mut bad_block = BlockOutput::silent();
    bad_block.main_l[0] = f32::NAN;
    assert!(crate::m1::check_block_output_clean(&bad_block, "ctx").is_err());

    let mut dst = Vec::new();
    crate::m1::append_block_main_stereo(&block, &mut dst);
    assert_eq!(dst.len(), 128);

    let model = AppModel::new();
    let plan = view(&model.snapshot());
    let _ = crate::m1::plan_contains_text(&plan, "SP16");
    let _ = crate::m1::find_hit_center(&plan, UiMsg::NavScreen(ScreenId::Home), "home");

    let dir = temp_dir("wavhelper");
    fs::create_dir_all(&dir).unwrap();
    let mono = crate::m1::make_sine_sample(440.0, 256, 0.5, 16);
    let mut interleaved = Vec::with_capacity(mono.len() * 2);
    for &s in &mono {
        interleaved.push(s);
        interleaved.push(s);
    }
    let art = crate::m1::write_and_verify_wav(&dir, "helper.wav", &interleaved, 0.1).unwrap();
    assert_eq!(art.filename, "helper.wav");
    assert!(art.path.is_file());

    let bad_samples = vec![f32::NAN, 0.0];
    assert!(crate::m1::write_and_verify_wav(&dir, "bad.wav", &bad_samples, 0.1).is_err());

    let cdir = temp_dir("cleanup2");
    fs::create_dir_all(&cdir).unwrap();
    fs::write(cdir.join("bundle"), b"x").unwrap();
    fs::write(cdir.join("bundle.wav"), b"x").unwrap();
    fs::create_dir_all(cdir.join("bundle.dir")).unwrap();
    crate::m1::cleanup_bundle_artifacts(&cdir, "bundle");
    assert!(!cdir.join("bundle").exists());
    assert!(!cdir.join("bundle.wav").exists());
    assert!(!cdir.join("bundle.dir").exists());

    let missing = temp_dir("missing_parent2").join("child");
    crate::m1::cleanup_bundle_artifacts(&missing, "x");

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&cdir);
}

#[test]
fn ola_d_sim_smoke_helpers_extra_coverage() {
    use sp16_model::AppModel;
    use sp16_ui::view;

    assert!(!crate::smoke::default_out_dir().as_os_str().is_empty());

    let dir = temp_dir("smoke_extra");
    fs::create_dir_all(&dir).unwrap();
    let rep = crate::run_headless_smoke_with_scope(&dir, crate::WorkflowScope::M0).unwrap();
    assert_eq!(rep.workflows.len(), 3);
    let png_bytes = fs::read(dir.join("home.png")).unwrap();
    crate::smoke::verify_png_bytes(&png_bytes, "home.png").unwrap();

    let model = AppModel::new();
    let plan = view(&model.snapshot());
    assert!(crate::smoke::verify_plan_invariants(&plan, true).is_ok());
    assert!(crate::smoke::verify_plan_invariants(&plan, false).is_err());

    let mut bad = plan.clone();
    bad.hit_targets.clear();
    assert!(crate::smoke::verify_plan_invariants(&bad, true).is_err());

    let mut bad2 = plan.clone();
    bad2.lamp_frame.dimmer = 0;
    assert!(crate::smoke::verify_plan_invariants(&bad2, true).is_err());

    let _ = fs::remove_dir_all(&dir);
}

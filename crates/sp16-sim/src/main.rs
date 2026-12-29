#![forbid(unsafe_code)]

mod m1;
mod m2;
mod m3;
mod smoke;
mod w3;
mod wav;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

pub use m1::{
    WavArtifactReport, WorkflowRecord, WorkflowScope, REQUIRED_M1_PNGS, REQUIRED_M1_WAVS,
};
pub use m2::{REQUIRED_M2_PNGS, REQUIRED_M2_WAVS};
pub use m3::{
    DEFAULT_SOAK_BLOCKS, MAX_SOAK_BLOCKS, MAX_SOAK_RSS_BYTES, REQUIRED_M3_PNGS, REQUIRED_M3_WAVS,
};
pub use smoke::{
    default_out_dir, render_parity_suite, run_headless_smoke, run_headless_smoke_with_options,
    run_headless_smoke_with_scope, SmokeReport, REQUIRED_SCREEN_PNGS,
};
pub use w3::{REQUIRED_W3_PNGS, REQUIRED_W3_WAVS};
pub use wav::{encode_wav_stereo_f32, verify_wav_stereo_pcm16, write_wav_stereo_f32, WavStats};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Eq, PartialEq, Debug)]
enum CliAction {
    Version,
    Help,
    HeadlessSmoke {
        out_dir: PathBuf,
        scope: WorkflowScope,
        soak_blocks: usize,
    },
    RenderParitySuite {
        out_dir: PathBuf,
    },
}

fn parse_soak_blocks(raw: &str) -> Result<usize, String> {
    let parsed = raw
        .parse::<usize>()
        .map_err(|_| format!("invalid --soak-blocks value '{raw}' (expected positive integer)"))?;
    if parsed == 0 || parsed > MAX_SOAK_BLOCKS {
        return Err(format!(
            "--soak-blocks value {parsed} out of range (expected 1..={MAX_SOAK_BLOCKS})"
        ));
    }
    Ok(parsed)
}

fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = String>,
{
    let items: Vec<String> = args.into_iter().collect();
    if items.is_empty() {
        return Ok(CliAction::Help);
    }

    match items[0].as_str() {
        "--version" | "-V" if items.len() == 1 => return Ok(CliAction::Version),
        "--help" | "-h" if items.len() == 1 => return Ok(CliAction::Help),
        _ => {}
    }

    let mut headless_smoke = false;
    let mut render_parity_suite = false;
    let mut out_dir: Option<PathBuf> = None;
    let mut scope = WorkflowScope::All;
    let mut soak_blocks = DEFAULT_SOAK_BLOCKS;

    let mut idx = 0usize;
    while idx < items.len() {
        let arg = items[idx].as_str();
        if arg == "--headless-smoke" {
            headless_smoke = true;
            idx += 1;
        } else if arg == "--render-parity-suite" {
            render_parity_suite = true;
            if let Some(val) = items.get(idx + 1) {
                if !val.starts_with('-') {
                    if val.is_empty() {
                        return Err("--render-parity-suite out_dir cannot be empty".to_owned());
                    }
                    out_dir = Some(PathBuf::from(val));
                    idx += 2;
                    continue;
                }
            }
            idx += 1;
            continue;
        } else if let Some(val) = arg.strip_prefix("--render-parity-suite=") {
            render_parity_suite = true;
            if val.is_empty() {
                return Err("--render-parity-suite out_dir cannot be empty".to_owned());
            }
            out_dir = Some(PathBuf::from(val));
            idx += 1;
        } else if let Some(val) = arg.strip_prefix("--out-dir=") {
            if val.is_empty() {
                return Err("--out-dir cannot be empty".to_owned());
            }
            out_dir = Some(PathBuf::from(val));
            idx += 1;
        } else if arg == "--out-dir" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --out-dir".to_owned());
            };
            if val.is_empty() {
                return Err("--out-dir cannot be empty".to_owned());
            }
            out_dir = Some(PathBuf::from(val));
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--wf=") {
            let Some(parsed) = WorkflowScope::parse(val) else {
                return Err(format!(
                    "unsupported --wf scope '{val}' (expected 'all', 'm0', 'm1', 'm2', or 'm3')"
                ));
            };
            scope = parsed;
            idx += 1;
        } else if arg == "--wf" {
            let Some(val) = items.get(idx + 1) else {
                return Err(
                    "missing value for --wf (expected 'all', 'm0', 'm1', 'm2', or 'm3')".to_owned(),
                );
            };
            let Some(parsed) = WorkflowScope::parse(val) else {
                return Err(format!(
                    "unsupported --wf scope '{val}' (expected 'all', 'm0', 'm1', 'm2', or 'm3')"
                ));
            };
            scope = parsed;
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--soak-blocks=") {
            soak_blocks = parse_soak_blocks(val)?;
            idx += 1;
        } else if arg == "--soak-blocks" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --soak-blocks".to_owned());
            };
            soak_blocks = parse_soak_blocks(val)?;
            idx += 2;
        } else {
            return Err(format!("unknown argument '{arg}' (use --help)"));
        }
    }

    if render_parity_suite && headless_smoke {
        return Err("use either --headless-smoke or --render-parity-suite (not both)".to_owned());
    }
    if render_parity_suite {
        let out_dir =
            out_dir.ok_or_else(|| "missing --render-parity-suite <out_dir>".to_owned())?;
        return Ok(CliAction::RenderParitySuite { out_dir });
    }
    if !headless_smoke {
        return Err("missing --headless-smoke flag (use --help)".to_owned());
    }

    Ok(CliAction::HeadlessSmoke {
        out_dir: out_dir.unwrap_or_else(default_out_dir),
        scope,
        soak_blocks,
    })
}

fn print_usage() {
    println!("sp16-sim {VERSION} - SP16:LIVE v3 Desktop & Headless Simulator");
    println!("Usage:");
    println!("  sp16-sim [--version | -V]");
    println!(
        "  sp16-sim --headless-smoke [--out-dir <dir>] [--wf all|m0|m1|m2|m3] [--soak-blocks <N>]"
    );
    println!("  sp16-sim --render-parity-suite [--out-dir <dir>] [<out_dir>]");
    println!("  sp16-sim [--help | -h]");
}

fn main() -> ExitCode {
    match parse_cli_args(env::args().skip(1)) {
        Ok(CliAction::Version) => {
            println!("sp16-sim {VERSION}");
            ExitCode::SUCCESS
        }
        Ok(CliAction::Help) => {
            print_usage();
            ExitCode::SUCCESS
        }
        Ok(CliAction::HeadlessSmoke {
            out_dir,
            scope,
            soak_blocks,
        }) => match run_headless_smoke_with_options(&out_dir, scope, soak_blocks) {
            Ok(report) => {
                let count = report.workflows.len();
                let soak_note = match (report.soak_blocks, report.rss_bytes) {
                    (Some(blks), Some(rss)) => format!(
                        ", soak={blks} blks rss={:.1} MiB",
                        (rss as f64) / (1024.0 * 1024.0)
                    ),
                    _ => String::new(),
                };
                println!(
                    "sp16-sim --headless-smoke: PASS ({}: {count}/{count} PASS, {} distinct 800x480 PNGs, {} WAVs, primary_wav={} rms={:.3} peak={:.3}{soak_note}, report={}, out={})",
                    report.scope.label(),
                    report.png_files.len(),
                    report.wav_artifacts.len(),
                    report.wav_path.file_name().map_or_else(
                        || "wav".to_owned(),
                        |n| n.to_string_lossy().into_owned()
                    ),
                    report.wav_stats.rms,
                    report.wav_stats.peak_abs,
                    report.report_json_path.display(),
                    report.out_dir.display()
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16-sim --headless-smoke: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::RenderParitySuite { out_dir }) => match render_parity_suite(&out_dir) {
            Ok(report) => {
                println!(
                    "sp16-sim --render-parity-suite: PASS ({} PNGs in {:.1} ms, out={})",
                    report.png_files.len(),
                    report.render_ms,
                    report.out_dir.display()
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16-sim --render-parity-suite: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        Err(err) => {
            eprintln!("sp16-sim: {err}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SMOKE_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn cli_parser_supports_headless_smoke_out_dir_wf_scope_and_soak_blocks() {
        assert_eq!(parse_cli_args(Vec::<String>::new()), Ok(CliAction::Help));
        assert_eq!(
            parse_cli_args(["--version".to_owned()]),
            Ok(CliAction::Version)
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--out-dir".to_owned(),
                "/tmp/custom-sim-out".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-out"),
                scope: WorkflowScope::All,
                soak_blocks: DEFAULT_SOAK_BLOCKS,
            })
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--out-dir=/tmp/custom-sim-out-2".to_owned(),
                "--wf=m1".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-out-2"),
                scope: WorkflowScope::M1,
                soak_blocks: DEFAULT_SOAK_BLOCKS,
            })
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--wf".to_owned(),
                "m0".to_owned(),
                "--out-dir=/tmp/custom-sim-m0".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-m0"),
                scope: WorkflowScope::M0,
                soak_blocks: DEFAULT_SOAK_BLOCKS,
            })
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--wf".to_owned(),
                "m2".to_owned(),
                "--out-dir=/tmp/custom-sim-m2".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-m2"),
                scope: WorkflowScope::M2,
                soak_blocks: DEFAULT_SOAK_BLOCKS,
            })
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--wf".to_owned(),
                "m3".to_owned(),
                "--soak-blocks".to_owned(),
                "10000".to_owned(),
                "--out-dir=/tmp/custom-sim-m3".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-m3"),
                scope: WorkflowScope::M3,
                soak_blocks: 10_000,
            })
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--soak-blocks=2048".to_owned(),
                "--out-dir=/tmp/custom-sim-soak".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-soak"),
                scope: WorkflowScope::All,
                soak_blocks: 2_048,
            })
        );
        assert!(parse_cli_args([
            "--headless-smoke".to_owned(),
            "--wf".to_owned(),
            "m4".to_owned(),
        ])
        .is_err());
        assert!(parse_cli_args([
            "--headless-smoke".to_owned(),
            "--soak-blocks".to_owned(),
            "0".to_owned(),
        ])
        .is_err());
        assert!(parse_cli_args(["--out-dir".to_owned(), "/tmp/only".to_owned()]).is_err());
    }

    #[test]
    fn headless_smoke_wf01_to_wf22_generates_verified_artifacts() {
        let pid = std::process::id();
        let seq = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("sp16_sim_unit_smoke_all_{pid}_{seq}"));

        let res = run_headless_smoke(&dir);
        assert!(res.is_ok(), "run_headless_smoke failed: {:?}", res.err());
        if let Ok(report) = res {
            assert_eq!(report.scope, WorkflowScope::All);
            assert_eq!(report.workflows.len(), 22);
            assert_eq!(
                report.png_files.len(),
                REQUIRED_SCREEN_PNGS.len()
                    + REQUIRED_M1_PNGS.len()
                    + REQUIRED_M2_PNGS.len()
                    + REQUIRED_M3_PNGS.len()
                    + REQUIRED_W3_PNGS.len()
            );
            assert_eq!(report.png_files.len(), 33);
            assert_eq!(
                report.wav_artifacts.len(),
                1 + REQUIRED_M1_WAVS.len()
                    + REQUIRED_M2_WAVS.len()
                    + REQUIRED_M3_WAVS.len()
                    + REQUIRED_W3_WAVS.len()
            );
            assert_eq!(report.wav_artifacts.len(), 11);
            assert!(report.wav_path.is_file());
            assert!(report.config_path.as_ref().is_some_and(|p| p.is_file()));
            assert!(report.bundle_path.as_ref().is_some_and(|p| p.is_dir()));
            assert!(report.prj_dir.as_ref().is_some_and(|p| p.is_dir()));
            assert_eq!(report.soak_blocks, Some(DEFAULT_SOAK_BLOCKS));
            assert!(report
                .rss_bytes
                .is_some_and(|rss| rss > 0 && rss <= MAX_SOAK_RSS_BYTES));
            assert!(report.report_json_path.is_file());
            assert!(dir.join("w2g-m1-report.json").is_file());
            assert!(dir.join("w2g-m2-report.json").is_file());
            assert!(dir.join("w2g-v1-report.json").is_file());

            for name in REQUIRED_SCREEN_PNGS
                .iter()
                .chain(REQUIRED_M1_PNGS.iter())
                .chain(REQUIRED_M2_PNGS.iter())
                .chain(REQUIRED_M3_PNGS.iter())
                .chain(REQUIRED_W3_PNGS.iter())
            {
                assert!(dir.join(name).is_file(), "missing PNG {name}");
            }
            for name in REQUIRED_M1_WAVS
                .iter()
                .chain(REQUIRED_M2_WAVS.iter())
                .chain(REQUIRED_M3_WAVS.iter())
                .chain(REQUIRED_W3_WAVS.iter())
            {
                assert!(dir.join(name).is_file(), "missing WAV {name}");
            }
            let report_text = fs::read_to_string(&report.report_json_path);
            assert!(report_text.is_ok());
            if let Ok(json) = report_text {
                assert!(json.contains("\"passed_workflows\": 22"));
                assert!(json.contains("\"workflow_range\": \"WF-01..WF-22\""));
                assert!(json.contains("\"id\": \"WF-01\""));
                assert!(json.contains("\"id\": \"WF-18\""));
                assert!(json.contains("\"id\": \"WF-19\""));
                assert!(json.contains("\"id\": \"WF-22\""));
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn headless_smoke_supports_m0_m1_m2_m3_and_w3_scoped_runs() {
        let pid = std::process::id();
        let seq_m0 = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir_m0 = env::temp_dir().join(format!("sp16_sim_unit_m0_{pid}_{seq_m0}"));
        let m0 = run_headless_smoke_with_scope(&dir_m0, WorkflowScope::M0);
        assert!(m0.is_ok(), "m0 scope failed: {:?}", m0.err());
        if let Ok(rep) = m0 {
            assert_eq!(rep.workflows.len(), 3);
            assert_eq!(rep.png_files.len(), REQUIRED_SCREEN_PNGS.len());
            assert_eq!(rep.wav_artifacts.len(), 1);
            assert!(rep.report_json_path.is_file());
        }
        let _ = fs::remove_dir_all(&dir_m0);

        let seq_m1 = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir_m1 = env::temp_dir().join(format!("sp16_sim_unit_m1_{pid}_{seq_m1}"));
        let m1 = run_headless_smoke_with_scope(&dir_m1, WorkflowScope::M1);
        assert!(m1.is_ok(), "m1 scope failed: {:?}", m1.err());
        if let Ok(rep) = m1 {
            assert_eq!(rep.workflows.len(), 9);
            assert_eq!(rep.png_files.len(), REQUIRED_M1_PNGS.len());
            assert_eq!(rep.wav_artifacts.len(), REQUIRED_M1_WAVS.len());
            assert!(rep.bundle_path.as_ref().is_some_and(|p| p.is_dir()));
            assert!(rep.report_json_path.is_file());
        }
        let _ = fs::remove_dir_all(&dir_m1);

        let seq_m2 = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir_m2 = env::temp_dir().join(format!("sp16_sim_unit_m2_{pid}_{seq_m2}"));
        let m2 = run_headless_smoke_with_scope(&dir_m2, WorkflowScope::M2);
        assert!(m2.is_ok(), "m2 scope failed: {:?}", m2.err());
        if let Ok(rep) = m2 {
            assert_eq!(rep.workflows.len(), 5);
            assert_eq!(rep.png_files.len(), REQUIRED_M2_PNGS.len());
            assert_eq!(rep.wav_artifacts.len(), REQUIRED_M2_WAVS.len());
            assert!(rep.report_json_path.is_file());
            assert!(dir_m2.join("w2g-m2-report.json").is_file());
        }
        let _ = fs::remove_dir_all(&dir_m2);

        let seq_m3 = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir_m3 = env::temp_dir().join(format!("sp16_sim_unit_m3_{pid}_{seq_m3}"));
        let m3 = run_headless_smoke_with_options(&dir_m3, WorkflowScope::M3, 256);
        assert!(m3.is_ok(), "m3 scope failed: {:?}", m3.err());
        if let Ok(rep) = m3 {
            assert_eq!(rep.workflows.len(), 1);
            assert_eq!(rep.png_files.len(), REQUIRED_M3_PNGS.len());
            assert_eq!(rep.wav_artifacts.len(), REQUIRED_M3_WAVS.len());
            assert_eq!(rep.soak_blocks, Some(256));
            assert!(rep.prj_dir.as_ref().is_some_and(|p| p.is_dir()));
            assert!(rep.report_json_path.is_file());
            assert!(dir_m3.join("w2g-v1-report.json").is_file());
        }
        let _ = fs::remove_dir_all(&dir_m3);

        let seq_w3 = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir_w3 = env::temp_dir().join(format!("sp16_sim_unit_w3_{pid}_{seq_w3}"));
        let w3 = run_headless_smoke_with_scope(&dir_w3, WorkflowScope::W3);
        assert!(w3.is_ok(), "w3 scope failed: {:?}", w3.err());
        if let Ok(rep) = w3 {
            assert_eq!(rep.workflows.len(), 4);
            assert_eq!(rep.png_files.len(), REQUIRED_W3_PNGS.len());
            assert_eq!(rep.wav_artifacts.len(), REQUIRED_W3_WAVS.len());
            assert!(rep.report_json_path.is_file());
        }
        let _ = fs::remove_dir_all(&dir_w3);
    }

    #[test]
    fn cli_parser_supports_render_parity_suite_variants() {
        assert_eq!(
            parse_cli_args([
                "--render-parity-suite".to_owned(),
                "--out-dir".to_owned(),
                "/tmp/rps-outdir".to_owned(),
            ]),
            Ok(CliAction::RenderParitySuite {
                out_dir: PathBuf::from("/tmp/rps-outdir"),
            })
        );
        assert_eq!(
            parse_cli_args([
                "--render-parity-suite".to_owned(),
                "--out-dir=/tmp/rps-eq".to_owned(),
            ]),
            Ok(CliAction::RenderParitySuite {
                out_dir: PathBuf::from("/tmp/rps-eq"),
            })
        );
        assert_eq!(
            parse_cli_args([
                "--render-parity-suite".to_owned(),
                "/tmp/rps-pos".to_owned(),
            ]),
            Ok(CliAction::RenderParitySuite {
                out_dir: PathBuf::from("/tmp/rps-pos"),
            })
        );
        assert_eq!(
            parse_cli_args(["--render-parity-suite=/tmp/rps-eq2".to_owned()]),
            Ok(CliAction::RenderParitySuite {
                out_dir: PathBuf::from("/tmp/rps-eq2"),
            })
        );
    }
}

#[cfg(test)]
mod ola_d_sim_coverage;

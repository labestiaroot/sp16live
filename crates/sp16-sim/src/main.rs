#![forbid(unsafe_code)]

mod m1;
mod m2;
mod smoke;
mod wav;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

pub use m1::{
    WavArtifactReport, WorkflowRecord, WorkflowScope, REQUIRED_M1_PNGS, REQUIRED_M1_WAVS,
};
pub use m2::{REQUIRED_M2_PNGS, REQUIRED_M2_WAVS};
pub use smoke::{
    default_out_dir, run_headless_smoke, run_headless_smoke_with_scope, SmokeReport,
    REQUIRED_SCREEN_PNGS,
};
pub use wav::{encode_wav_stereo_f32, verify_wav_stereo_pcm16, write_wav_stereo_f32, WavStats};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Eq, PartialEq, Debug)]
enum CliAction {
    Version,
    Help,
    HeadlessSmoke {
        out_dir: PathBuf,
        scope: WorkflowScope,
    },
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
    let mut out_dir: Option<PathBuf> = None;
    let mut scope = WorkflowScope::All;

    let mut idx = 0usize;
    while idx < items.len() {
        let arg = items[idx].as_str();
        if arg == "--headless-smoke" {
            headless_smoke = true;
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
                    "unsupported --wf scope '{val}' (expected 'all', 'm0', 'm1', or 'm2')"
                ));
            };
            scope = parsed;
            idx += 1;
        } else if arg == "--wf" {
            let Some(val) = items.get(idx + 1) else {
                return Err(
                    "missing value for --wf (expected 'all', 'm0', 'm1', or 'm2')".to_owned(),
                );
            };
            let Some(parsed) = WorkflowScope::parse(val) else {
                return Err(format!(
                    "unsupported --wf scope '{val}' (expected 'all', 'm0', 'm1', or 'm2')"
                ));
            };
            scope = parsed;
            idx += 2;
        } else {
            return Err(format!("unknown argument '{arg}' (use --help)"));
        }
    }

    if !headless_smoke {
        return Err("missing --headless-smoke flag (use --help)".to_owned());
    }

    Ok(CliAction::HeadlessSmoke {
        out_dir: out_dir.unwrap_or_else(default_out_dir),
        scope,
    })
}

fn print_usage() {
    println!("sp16-sim {VERSION} - SP16:LIVE v3 Desktop & Headless Simulator");
    println!("Usage:");
    println!("  sp16-sim [--version | -V]");
    println!("  sp16-sim --headless-smoke [--out-dir <dir>] [--wf all|m0|m1|m2]");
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
        Ok(CliAction::HeadlessSmoke { out_dir, scope }) => {
            match run_headless_smoke_with_scope(&out_dir, scope) {
                Ok(report) => {
                    let count = report.workflows.len();
                    println!(
                        "sp16-sim --headless-smoke: PASS ({}: {count}/{count} PASS, {} distinct 800x480 PNGs, {} WAVs, primary_wav={} rms={:.3} peak={:.3}, report={}, out={})",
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
            }
        }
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
    fn cli_parser_supports_headless_smoke_out_dir_and_wf_scope() {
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
            })
        );
        assert!(parse_cli_args([
            "--headless-smoke".to_owned(),
            "--wf".to_owned(),
            "m3".to_owned(),
        ])
        .is_err());
        assert!(parse_cli_args(["--out-dir".to_owned(), "/tmp/only".to_owned()]).is_err());
    }

    #[test]
    fn headless_smoke_wf01_to_wf17_generates_verified_artifacts() {
        let pid = std::process::id();
        let seq = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("sp16_sim_unit_smoke_all_{pid}_{seq}"));

        let res = run_headless_smoke(&dir);
        assert!(res.is_ok(), "run_headless_smoke failed: {:?}", res.err());
        if let Ok(report) = res {
            assert_eq!(report.scope, WorkflowScope::All);
            assert_eq!(report.workflows.len(), 17);
            assert_eq!(
                report.png_files.len(),
                REQUIRED_SCREEN_PNGS.len() + REQUIRED_M1_PNGS.len() + REQUIRED_M2_PNGS.len()
            );
            assert_eq!(
                report.wav_artifacts.len(),
                1 + REQUIRED_M1_WAVS.len() + REQUIRED_M2_WAVS.len()
            );
            assert!(report.wav_path.is_file());
            assert!(report.config_path.as_ref().is_some_and(|p| p.is_file()));
            assert!(report.bundle_path.as_ref().is_some_and(|p| p.is_dir()));
            assert!(report.report_json_path.is_file());
            assert!(dir.join("w2g-m1-report.json").is_file());
            assert!(dir.join("w2g-m2-report.json").is_file());

            for name in REQUIRED_SCREEN_PNGS
                .iter()
                .chain(REQUIRED_M1_PNGS.iter())
                .chain(REQUIRED_M2_PNGS.iter())
            {
                assert!(dir.join(name).is_file(), "missing PNG {name}");
            }
            for name in REQUIRED_M1_WAVS.iter().chain(REQUIRED_M2_WAVS.iter()) {
                assert!(dir.join(name).is_file(), "missing WAV {name}");
            }
            let report_text = fs::read_to_string(&report.report_json_path);
            assert!(report_text.is_ok());
            if let Ok(json) = report_text {
                assert!(json.contains("\"passed_workflows\": 17"));
                assert!(json.contains("\"id\": \"WF-01\""));
                assert!(json.contains("\"id\": \"WF-12\""));
                assert!(json.contains("\"id\": \"WF-17\""));
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn headless_smoke_supports_m0_m1_and_m2_scoped_runs() {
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
    }
}

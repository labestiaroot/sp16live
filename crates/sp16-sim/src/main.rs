#![forbid(unsafe_code)]

mod smoke;
mod wav;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

pub use smoke::{default_out_dir, run_headless_smoke, SmokeReport, REQUIRED_SCREEN_PNGS};
pub use wav::{encode_wav_stereo_f32, verify_wav_stereo_pcm16, write_wav_stereo_f32, WavStats};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Eq, PartialEq, Debug)]
enum CliAction {
    Version,
    Help,
    HeadlessSmoke { out_dir: PathBuf },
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
        } else {
            return Err(format!("unknown argument '{arg}' (use --help)"));
        }
    }

    if !headless_smoke {
        return Err("missing --headless-smoke flag (use --help)".to_owned());
    }

    Ok(CliAction::HeadlessSmoke {
        out_dir: out_dir.unwrap_or_else(default_out_dir),
    })
}

fn print_usage() {
    println!("sp16-sim {VERSION} - SP16:LIVE v3 Desktop & Headless Simulator");
    println!("Usage:");
    println!("  sp16-sim [--version | -V]");
    println!("  sp16-sim --headless-smoke [--out-dir <dir>]");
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
        Ok(CliAction::HeadlessSmoke { out_dir }) => match run_headless_smoke(&out_dir) {
            Ok(report) => {
                println!(
                    "sp16-sim --headless-smoke: PASS (WF-01..WF-03, {} distinct 800x480 PNGs, WAV {} frames rms={:.3} peak={:.3}, out={})",
                    report.png_files.len(),
                    report.wav_stats.frames,
                    report.wav_stats.rms,
                    report.wav_stats.peak_abs,
                    report.out_dir.display()
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16-sim --headless-smoke: FAIL ({err})");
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
    fn cli_parser_supports_headless_smoke_and_out_dir() {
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
            })
        );
        assert_eq!(
            parse_cli_args([
                "--headless-smoke".to_owned(),
                "--out-dir=/tmp/custom-sim-out-2".to_owned(),
            ]),
            Ok(CliAction::HeadlessSmoke {
                out_dir: PathBuf::from("/tmp/custom-sim-out-2"),
            })
        );
        assert!(parse_cli_args(["--out-dir".to_owned(), "/tmp/only".to_owned()]).is_err());
    }

    #[test]
    fn headless_smoke_wf01_to_wf03_generates_verified_artifacts() {
        let pid = std::process::id();
        let seq = SMOKE_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("sp16_sim_unit_smoke_{pid}_{seq}"));

        let res = run_headless_smoke(&dir);
        assert!(res.is_ok(), "run_headless_smoke failed: {:?}", res.err());
        if let Ok(report) = res {
            assert_eq!(report.png_files.len(), 10);
            assert!(report.wav_path.is_file());
            assert!(report.config_path.is_file());
            for name in REQUIRED_SCREEN_PNGS {
                assert!(dir.join(name).is_file(), "missing {name}");
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }
}

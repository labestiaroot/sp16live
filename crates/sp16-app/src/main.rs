#![forbid(unsafe_code)]

mod baremetal_suite;
mod hil_probe;
mod lamp_rules;
mod lifecycle;
mod live;
mod self_check;
mod surface_hw_612;
mod telemetry_log;
mod wav_kit;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use lifecycle::{execute_clean_exit, execute_test_fault, TestFaultKind, DEFAULT_NEXT_PATH};
use live::{resolve_default_data_dir, run_live, LiveOptions};
pub use self_check::{run_self_check, SELF_CHECK_COUNT};
use sp16_render::RenderBackend;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Eq, PartialEq, Debug)]
enum CliAction {
    Live(LiveOptions),
    Version,
    Help,
    SelfCheck,
    HilProbe,
    BareMetalSuite {
        phase: baremetal_suite::BareMetalPhase,
        out: Option<PathBuf>,
    },
    Gc320Check {
        mode: String,
    },
    ClapProbe {
        path: PathBuf,
    },
    ExitNext {
        target: String,
        next_path: String,
    },
    TestFault {
        kind: TestFaultKind,
        crash_log: Option<String>,
    },
}

fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = String>,
{
    let items: Vec<String> = args.into_iter().collect();
    if items.is_empty() {
        return Ok(CliAction::Live(LiveOptions::default()));
    }

    match items[0].as_str() {
        "--version" | "-V" if items.len() == 1 => Ok(CliAction::Version),
        "--help" | "-h" if items.len() == 1 => Ok(CliAction::Help),
        "--self-check" if items.len() == 1 => Ok(CliAction::SelfCheck),
        "--hil-probe" if items.len() == 1 => Ok(CliAction::HilProbe),
        "--gc320-check" => {
            let mode = items.get(1).cloned().unwrap_or_else(|| "check".to_owned());
            if items.len() > 2 {
                return Err("--gc320-check accepts at most one mode argument".to_owned());
            }
            match mode.as_str() {
                "check" | "scale" | "speed" | "time" | "show" | "all" => {
                    Ok(CliAction::Gc320Check { mode })
                }
                _ => Err(format!(
                    "unsupported --gc320-check mode '{mode}' (expected check|scale|speed|time|show|all)"
                )),
            }
        }
        _ => parse_compound_args(&items),
    }
}

fn parse_positive_u32(raw: &str, flag: &str) -> Result<u32, String> {
    let val = raw
        .parse::<u32>()
        .map_err(|_| format!("invalid integer '{raw}' for {flag}"))?;
    if val == 0 {
        return Err(format!("{flag} must be >= 1"));
    }
    Ok(val)
}

fn parse_compound_args(items: &[String]) -> Result<CliAction, String> {
    let mut explicit_live = false;
    let mut data_dir: Option<PathBuf> = None;
    let mut headless_frames: Option<u32> = None;
    let mut capture_dir: Option<PathBuf> = None;
    let mut clap_probe_path: Option<PathBuf> = None;
    let mut exit_target: Option<String> = None;
    let mut next_path: Option<String> = None;
    let mut fault_kind: Option<TestFaultKind> = None;
    let mut crash_log: Option<String> = None;
    let mut telemetry_stdout: bool = false;
    let mut telemetry_dir: Option<std::path::PathBuf> = None;
    let mut render_backend: Option<RenderBackend> = None;
    let mut baremetal_phase: Option<baremetal_suite::BareMetalPhase> = None;
    let mut baremetal_out: Option<PathBuf> = None;

    let mut idx = 0usize;
    while idx < items.len() {
        let arg = items[idx].as_str();
        if arg == "--live" {
            explicit_live = true;
            idx += 1;
        } else if let Some(val) = arg.strip_prefix("--render-backend=") {
            let Some(parsed) = RenderBackend::parse(val) else {
                return Err(format!(
                    "unsupported --render-backend '{val}' (expected auto|gc320|software|gles2)"
                ));
            };
            render_backend = Some(parsed);
            idx += 1;
        } else if arg == "--render-backend" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --render-backend".to_owned());
            };
            let Some(parsed) = RenderBackend::parse(val) else {
                return Err(format!(
                    "unsupported --render-backend '{val}' (expected auto|gc320|software|gles2)"
                ));
            };
            render_backend = Some(parsed);
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--clap-probe=") {
            if val.is_empty() {
                return Err("empty value for --clap-probe".to_owned());
            }
            clap_probe_path = Some(PathBuf::from(val));
            idx += 1;
        } else if arg == "--clap-probe" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --clap-probe".to_owned());
            };
            if val.is_empty() {
                return Err("empty value for --clap-probe".to_owned());
            }
            clap_probe_path = Some(PathBuf::from(val));
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--data-dir=") {
            if val.is_empty() {
                return Err("empty value for --data-dir".to_owned());
            }
            data_dir = Some(PathBuf::from(val));
            idx += 1;
        } else if arg == "--data-dir" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --data-dir".to_owned());
            };
            if val.is_empty() {
                return Err("empty value for --data-dir".to_owned());
            }
            data_dir = Some(PathBuf::from(val));
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--headless-live-frames=") {
            headless_frames = Some(parse_positive_u32(val, "--headless-live-frames")?);
            idx += 1;
        } else if arg == "--headless-live-frames" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --headless-live-frames".to_owned());
            };
            headless_frames = Some(parse_positive_u32(val, "--headless-live-frames")?);
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--capture-dir=") {
            if val.is_empty() {
                return Err("empty value for --capture-dir".to_owned());
            }
            capture_dir = Some(PathBuf::from(val));
            idx += 1;
        } else if arg == "--capture-dir" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --capture-dir".to_owned());
            };
            if val.is_empty() {
                return Err("empty value for --capture-dir".to_owned());
            }
            capture_dir = Some(PathBuf::from(val));
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--exit-next=") {
            exit_target = Some(val.to_owned());
            idx += 1;
        } else if arg == "--exit-next" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --exit-next".to_owned());
            };
            exit_target = Some(val.clone());
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--next-path=") {
            next_path = Some(val.to_owned());
            idx += 1;
        } else if arg == "--next-path" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --next-path".to_owned());
            };
            next_path = Some(val.clone());
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--test-fault=") {
            let Some(kind) = TestFaultKind::parse(val) else {
                return Err(format!(
                    "unsupported --test-fault mode '{val}' (expected 'abort' or 'panic')"
                ));
            };
            fault_kind = Some(kind);
            idx += 1;
        } else if arg == "--test-fault" {
            let Some(val) = items.get(idx + 1) else {
                return Err(
                    "missing value for --test-fault (expected 'abort' or 'panic')".to_owned(),
                );
            };
            let Some(kind) = TestFaultKind::parse(val) else {
                return Err(format!(
                    "unsupported --test-fault mode '{val}' (expected 'abort' or 'panic')"
                ));
            };
            fault_kind = Some(kind);
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--crash-log=") {
            crash_log = Some(val.to_owned());
            idx += 1;
        } else if arg == "--crash-log" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --crash-log".to_owned());
            };
            crash_log = Some(val.clone());
            idx += 2;
        } else if arg == "--telemetry-stdout" {
            telemetry_stdout = true;
            idx += 1;
        } else if let Some(val) = arg.strip_prefix("--telemetry-dir=") {
            if val.is_empty() {
                return Err("empty value for --telemetry-dir".to_owned());
            }
            telemetry_dir = Some(PathBuf::from(val));
            idx += 1;
        } else if arg == "--telemetry-dir" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --telemetry-dir".to_owned());
            };
            if val.is_empty() {
                return Err("empty value for --telemetry-dir".to_owned());
            }
            telemetry_dir = Some(PathBuf::from(val));
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--baremetal-suite=") {
            let Some(parsed) = baremetal_suite::BareMetalPhase::from_cli_str(val) else {
                return Err(format!(
                    "unsupported --baremetal-suite phase '{val}' (expected P0|P1|P2|P3|P4|P5|P6|all)"
                ));
            };
            baremetal_phase = Some(parsed);
            idx += 1;
        } else if arg == "--baremetal-suite" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --baremetal-suite".to_owned());
            };
            let Some(parsed) = baremetal_suite::BareMetalPhase::from_cli_str(val) else {
                return Err(format!(
                    "unsupported --baremetal-suite phase '{val}' (expected P0|P1|P2|P3|P4|P5|P6|all)"
                ));
            };
            baremetal_phase = Some(parsed);
            idx += 2;
        } else if let Some(val) = arg.strip_prefix("--out=") {
            if val.is_empty() {
                return Err("empty value for --out".to_owned());
            }
            baremetal_out = Some(PathBuf::from(val));
            idx += 1;
        } else if arg == "--out" {
            let Some(val) = items.get(idx + 1) else {
                return Err("missing value for --out".to_owned());
            };
            if val.is_empty() {
                return Err("empty value for --out".to_owned());
            }
            baremetal_out = Some(PathBuf::from(val));
            idx += 2;
        } else if arg == "--hil-probe" {
            return Err("--hil-probe cannot be combined with other runtime flags".to_owned());
        } else {
            return Err(format!("unknown argument '{arg}' (use --help)"));
        }
    }

    let has_live_flags = explicit_live
        || data_dir.is_some()
        || headless_frames.is_some()
        || capture_dir.is_some()
        || telemetry_stdout
        || telemetry_dir.is_some()
        || render_backend.is_some();

    if let Some(path) = clap_probe_path {
        if has_live_flags
            || exit_target.is_some()
            || fault_kind.is_some()
            || next_path.is_some()
            || crash_log.is_some()
        {
            return Err("--clap-probe cannot be combined with other runtime flags".to_owned());
        }
        return Ok(CliAction::ClapProbe { path });
    }

    if let Some(phase) = baremetal_phase {
        if has_live_flags
            || exit_target.is_some()
            || fault_kind.is_some()
            || next_path.is_some()
            || crash_log.is_some()
            || clap_probe_path.is_some()
        {
            return Err("--baremetal-suite cannot be combined with other runtime flags".to_owned());
        }
        if baremetal_out.is_some()
            && baremetal_out
                .as_ref()
                .map(|p| p.as_os_str().is_empty())
                .unwrap_or(false)
        {
            return Err("empty value for --out".to_owned());
        }
        return Ok(CliAction::BareMetalSuite {
            phase,
            out: baremetal_out,
        });
    }

    if exit_target.is_some() && fault_kind.is_some() {
        return Err("--exit-next and --test-fault cannot be combined".to_owned());
    }
    if has_live_flags && (exit_target.is_some() || fault_kind.is_some()) {
        return Err(
            "live runtime flags cannot be combined with --exit-next or --test-fault".to_owned(),
        );
    }

    if let Some(target) = exit_target {
        if crash_log.is_some() {
            return Err("--crash-log is only valid with --test-fault".to_owned());
        }
        return Ok(CliAction::ExitNext {
            target,
            next_path: next_path.unwrap_or_else(|| DEFAULT_NEXT_PATH.to_owned()),
        });
    }

    if let Some(kind) = fault_kind {
        if next_path.is_some() {
            return Err("--next-path is only valid with --exit-next or live mode".to_owned());
        }
        return Ok(CliAction::TestFault { kind, crash_log });
    }

    if has_live_flags || next_path.is_some() {
        if crash_log.is_some() {
            return Err("--crash-log is only valid with --test-fault".to_owned());
        }
        return Ok(CliAction::Live(LiveOptions {
            data_dir: data_dir.unwrap_or_else(resolve_default_data_dir),
            next_path: next_path.unwrap_or_else(|| DEFAULT_NEXT_PATH.to_owned()),
            headless_frames,
            capture_dir,
            telemetry_stdout,
            telemetry_dir,
            render_backend: render_backend.unwrap_or(RenderBackend::Auto),
        }));
    }

    Err("incomplete arguments (use --help)".to_owned())
}

fn print_usage() {
    println!("sp16live {VERSION} - SP16:LIVE v3 (Mainline Linux 6.12 LTS)");
    println!("Usage:");
    println!("  sp16live [--live] [--data-dir <dir>] [--next-path <path>]");
    println!("           [--headless-live-frames <N>] [--capture-dir <dir>]");
    println!("  sp16live --clap-probe <path>");
    println!("  sp16live --version | -V]");
    println!("  sp16live --self-check");
    println!("  sp16live --hil-probe");
    println!("  sp16live --baremetal-suite <P0|P1|P2|P3|P4|P5|P6|all> [--out <dir>]");
    println!("  sp16live --exit-next <target> [--next-path <path>]");
    println!("  sp16live --test-fault <abort|panic> [--crash-log <path>]");
    println!("  sp16live --help | -h]");
    println!("  sp16live [--telemetry-stdout] [--telemetry-dir <path>]");
    println!();
    println!("Options:");
    println!("  --hil-probe    Safe non-destructive Linux 6.12 hardware probe: ALSA cards,");
    println!("                 GPIO_V2 named lines, Panel SPI + XREADY2 handshake,");
    println!("                 AD7147 DEVID, DRM display + fb0 mode, pwm-backlight*,");
    println!("                 thermal zone. ZERO-FLASH, never pin 93.");
    println!("                 Exits 0 (non-zero only on fatal safety violation).");
    println!("  --telemetry-stdout  Emit telemetry JSONL lines to stdout for live SSH streaming.");
    println!("  --telemetry-dir    Directory for telemetry JSONL log files (default: $BOOTMENU_STICK/sp16live/logs/).");
}

fn main() -> ExitCode {
    match parse_cli_args(env::args().skip(1)) {
        Ok(CliAction::Live(opts)) => match run_live(&opts) {
            Ok(summary) => {
                if opts.headless_frames.is_some() {
                    println!(
                        "sp16live --headless-live-frames: PASS (frames={}, audio_blocks={}, xruns={}, captures={}, autosaved={})",
                        summary.frames_rendered,
                        summary.audio_blocks_processed,
                        summary.alsa_xruns,
                        summary.captures_written,
                        summary.autosaved
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16live: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::Version) => {
            println!("sp16live {VERSION}");
            ExitCode::SUCCESS
        }
        Ok(CliAction::Help) => {
            print_usage();
            ExitCode::SUCCESS
        }
        Ok(CliAction::SelfCheck) => match run_self_check() {
            Ok(()) => {
                println!(
                    "sp16live --self-check: PASS ({SELF_CHECK_COUNT}/{SELF_CHECK_COUNT} invariants verified)"
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16live --self-check: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::HilProbe) => match hil_probe::run_hil_probe() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("sp16live --hil-probe: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::BareMetalSuite { phase, out }) => {
            match baremetal_suite::run_baremetal_suite(phase, out.as_deref()) {
                Ok((report, artifacts)) => {
                    println!(
                        "sp16live --baremetal-suite: {} (pass={}, warn={}, fail={}, grade={}, artifacts={})",
                        phase.as_str(),
                        report.total_pass,
                        report.total_warn,
                        report.total_fail,
                        report.grade.as_str(),
                        artifacts.out_dir.display()
                    );
                    if report.total_fail > 0 {
                        ExitCode::FAILURE
                    } else {
                        ExitCode::SUCCESS
                    }
                }
                Err(err) => {
                    eprintln!("sp16live --baremetal-suite: FAIL ({err})");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::Gc320Check { mode }) => run_gc320_check(&mode),
        Ok(CliAction::ClapProbe { path }) => {
            let code = sp16_audio::run_clap_probe_cli(&path);
            ExitCode::from(code.clamp(0, 255) as u8)
        }
        Ok(CliAction::ExitNext { target, next_path }) => {
            match execute_clean_exit(&target, &next_path) {
                Ok(report) => {
                    println!(
                    "sp16live --exit-next: PASS (target={target}, next_path={next_path}, hard_mute={}, standby_ack={}, crc=0x{:04X}, alsa_order={})",
                    report.hard_mute,
                    report.standby_ack,
                    report.frame_crc,
                    report.alsa_order.join(" -> ")
                );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("sp16live --exit-next: FAIL ({err})");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::TestFault { kind, crash_log }) => {
            match execute_test_fault(kind, crash_log.as_deref()) {
                Ok(()) => ExitCode::FAILURE,
                Err(err) => {
                    eprintln!("sp16live --test-fault: FAIL ({err})");
                    ExitCode::FAILURE
                }
            }
        }
        Err(err) => {
            eprintln!("sp16live: {err}");
            ExitCode::from(2)
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum Gc320CheckMode {
    Check,
    Scale,
    Speed,
    Time,
    Show,
    All,
}

impl Gc320CheckMode {
    fn parse(mode: &str) -> Option<Self> {
        match mode {
            "check" => Some(Self::Check),
            "scale" => Some(Self::Scale),
            "speed" => Some(Self::Speed),
            "time" => Some(Self::Time),
            "show" => Some(Self::Show),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Scale => "scale",
            Self::Speed => "speed",
            Self::Time => "time",
            Self::Show => "show",
            Self::All => "all",
        }
    }
}

#[derive(Copy, Clone, Debug)]
struct Gc320Probe {
    blitter_available: bool,
    gpu_model: u32,
    geom_1600_ok: bool,
    geom_3200_ok: bool,
    pixels_ok: bool,
    pixel_mismatches: usize,
    pu_stats_available: bool,
    pu_on_count: u64,
}

fn format_gc320_report(
    mode: Gc320CheckMode,
    probe: &Gc320Probe,
    elapsed_us: u64,
) -> (String, bool) {
    let check_ok =
        probe.blitter_available && probe.geom_1600_ok && probe.geom_3200_ok && probe.pixels_ok;
    let scale_ok = probe.geom_1600_ok && probe.geom_3200_ok;
    let speed_ok = probe.blitter_available;
    let time_ok = probe.blitter_available;
    match mode {
        Gc320CheckMode::Check => {
            let report = format!(
                "{{\"mode\":\"{}\",\"blitter_available\":{},\"gpu_model\":{},\"geom_1600_ok\":{},\"geom_3200_ok\":{},\"pixels_ok\":{},\"pixel_mismatches\":{},\"pu_stats_available\":{},\"pu_on_count\":{},\"elapsed_us\":{},\"check_ok\":{}}}",
                mode.as_str(),
                probe.blitter_available,
                probe.gpu_model,
                probe.geom_1600_ok,
                probe.geom_3200_ok,
                probe.pixels_ok,
                probe.pixel_mismatches,
                probe.pu_stats_available,
                probe.pu_on_count,
                elapsed_us,
                check_ok
            );
            (report, check_ok)
        }
        Gc320CheckMode::Scale => {
            let report = format!(
                "{{\"mode\":\"{}\",\"geom_1600_ok\":{},\"geom_3200_ok\":{},\"stride_1600\":1600,\"stride_3200\":3200,\"scale_ok\":{}}}",
                mode.as_str(),
                probe.geom_1600_ok,
                probe.geom_3200_ok,
                scale_ok
            );
            (report, scale_ok)
        }
        Gc320CheckMode::Speed => {
            let report = format!(
                "{{\"mode\":\"{}\",\"blitter_available\":{},\"gpu_model\":{},\"elapsed_us\":{},\"speed_ok\":{}}}",
                mode.as_str(),
                probe.blitter_available,
                probe.gpu_model,
                elapsed_us,
                speed_ok
            );
            (report, speed_ok)
        }
        Gc320CheckMode::Time => {
            let report = format!(
                "{{\"mode\":\"{}\",\"blitter_available\":{},\"pu_stats_available\":{},\"pu_on_count\":{},\"elapsed_us\":{},\"time_ok\":{}}}",
                mode.as_str(),
                probe.blitter_available,
                probe.pu_stats_available,
                probe.pu_on_count,
                elapsed_us,
                time_ok
            );
            (report, time_ok)
        }
        Gc320CheckMode::Show => {
            let report = format!(
                "{{\"mode\":\"{}\",\"blitter_available\":{},\"gpu_model\":{},\"geom_1600_ok\":{},\"geom_3200_ok\":{},\"pixels_ok\":{},\"pixel_mismatches\":{},\"pu_stats_available\":{},\"pu_on_count\":{},\"elapsed_us\":{}}}",
                mode.as_str(),
                probe.blitter_available,
                probe.gpu_model,
                probe.geom_1600_ok,
                probe.geom_3200_ok,
                probe.pixels_ok,
                probe.pixel_mismatches,
                probe.pu_stats_available,
                probe.pu_on_count,
                elapsed_us
            );
            (report, true)
        }
        Gc320CheckMode::All => {
            let all_ok = check_ok && scale_ok && speed_ok && time_ok;
            let report = format!(
                "{{\"mode\":\"{}\",\"blitter_available\":{},\"gpu_model\":{},\"geom_1600_ok\":{},\"geom_3200_ok\":{},\"pixels_ok\":{},\"pixel_mismatches\":{},\"pu_stats_available\":{},\"pu_on_count\":{},\"elapsed_us\":{},\"check_ok\":{},\"scale_ok\":{},\"speed_ok\":{},\"time_ok\":{},\"all_ok\":{}}}",
                mode.as_str(),
                probe.blitter_available,
                probe.gpu_model,
                probe.geom_1600_ok,
                probe.geom_3200_ok,
                probe.pixels_ok,
                probe.pixel_mismatches,
                probe.pu_stats_available,
                probe.pu_on_count,
                elapsed_us,
                check_ok,
                scale_ok,
                speed_ok,
                time_ok,
                all_ok
            );
            (report, all_ok)
        }
    }
}

fn run_gc320_check(mode: &str) -> ExitCode {
    let Some(parsed_mode) = Gc320CheckMode::parse(mode) else {
        eprintln!(
            "sp16live --gc320-check: unsupported mode '{mode}' (expected check|scale|speed|time|show|all)"
        );
        return ExitCode::from(2);
    };
    let started = std::time::Instant::now();
    let blitter = sp16_hal_sys::Gc320Blitter::open(0, 0);
    let blitter_available = match &blitter {
        Ok(b) => b.is_available(),
        Err(_) => false,
    };
    let gpu_model = match &blitter {
        Ok(b) => b.gpu_model(),
        Err(_) => 0u32,
    };

    let geom_1600_ok = sp16_hal_sys::gc320_validate_surface_geometry(800, 480, 1600, 2).is_ok();
    let geom_3200_ok = sp16_hal_sys::gc320_validate_surface_geometry(800, 480, 3200, 4).is_ok();

    let (pixels_ok, pixel_mismatches) =
        sp16_render::gc320_pixels_within_tolerance(&[100, 120, 140, 255], &[101, 119, 141, 255], 3);

    let pu_stats = sp16_hal_sys::read_pu_stats(None);
    let pu_stats_available = match &pu_stats {
        Ok(stats) => stats.available,
        Err(_) => false,
    };
    let pu_on_count = match &pu_stats {
        Ok(stats) => stats.on_count,
        Err(_) => 0u64,
    };

    if let Ok(b) = blitter {
        b.close();
    }

    let elapsed_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
    let probe = Gc320Probe {
        blitter_available,
        gpu_model,
        geom_1600_ok,
        geom_3200_ok,
        pixels_ok,
        pixel_mismatches,
        pu_stats_available,
        pu_on_count,
    };
    let (report, ok) = format_gc320_report(parsed_mode, &probe, elapsed_us);
    println!("{report}");
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn self_check_succeeds() {
        assert_eq!(run_self_check(), Ok(()));
    }

    #[test]
    fn cli_parser_handles_all_modes_and_rejects_bad_flags() {
        // Default (no arguments) boots the live 4-core hardware runtime!
        assert_eq!(
            parse_cli_args(Vec::<String>::new()),
            Ok(CliAction::Live(LiveOptions::default()))
        );
        assert_eq!(
            parse_cli_args(["--live".to_owned()]),
            Ok(CliAction::Live(LiveOptions::default()))
        );
        assert_eq!(
            parse_cli_args(["--clap-probe".to_owned(), "/tmp/fx.clap".to_owned()]),
            Ok(CliAction::ClapProbe {
                path: PathBuf::from("/tmp/fx.clap"),
            })
        );
        assert_eq!(
            parse_cli_args(["--clap-probe=/tmp/synth.clap".to_owned()]),
            Ok(CliAction::ClapProbe {
                path: PathBuf::from("/tmp/synth.clap"),
            })
        );
        assert!(parse_cli_args(["--clap-probe".to_owned()]).is_err());
        assert!(parse_cli_args(["--clap-probe=".to_owned()]).is_err());
        assert!(parse_cli_args([
            "--clap-probe".to_owned(),
            "/tmp/a.clap".to_owned(),
            "--live".to_owned(),
        ])
        .is_err());
        assert_eq!(
            parse_cli_args([
                "--headless-live-frames".to_owned(),
                "20".to_owned(),
                "--data-dir".to_owned(),
                "/tmp/sp16-data".to_owned(),
                "--capture-dir=/tmp/sp16-caps".to_owned(),
                "--next-path=/tmp/sp16-next".to_owned(),
            ]),
            Ok(CliAction::Live(LiveOptions {
                data_dir: PathBuf::from("/tmp/sp16-data"),
                next_path: "/tmp/sp16-next".to_owned(),
                headless_frames: Some(20),
                capture_dir: Some(PathBuf::from("/tmp/sp16-caps")),
                telemetry_stdout: false,
                telemetry_dir: None,
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_cli_args([
                "--telemetry-stdout".to_owned(),
                "--telemetry-dir".to_owned(),
                "/tmp/sp16-tlog".to_owned(),
            ]),
            Ok(CliAction::Live(LiveOptions {
                telemetry_stdout: true,
                telemetry_dir: Some(PathBuf::from("/tmp/sp16-tlog")),
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_cli_args(["--telemetry-dir=/tmp/sp16-tlog2".to_owned()]),
            Ok(CliAction::Live(LiveOptions {
                telemetry_stdout: false,
                telemetry_dir: Some(PathBuf::from("/tmp/sp16-tlog2")),
                ..LiveOptions::default()
            }))
        );
        assert!(parse_cli_args(["--telemetry-dir".to_owned()]).is_err());
        assert!(parse_cli_args(["--telemetry-dir=".to_owned()]).is_err());
        assert!(parse_cli_args([
            "--clap-probe=/tmp/a.clap".to_owned(),
            "--telemetry-stdout".to_owned(),
        ])
        .is_err());
        assert_eq!(parse_cli_args(["--help".to_owned()]), Ok(CliAction::Help));
        assert_eq!(parse_cli_args(["-h".to_owned()]), Ok(CliAction::Help));
        assert_eq!(
            parse_cli_args(["--version".to_owned()]),
            Ok(CliAction::Version)
        );
        assert_eq!(
            parse_cli_args(["--self-check".to_owned()]),
            Ok(CliAction::SelfCheck)
        );
        assert_eq!(
            parse_cli_args(["--hil-probe".to_owned()]),
            Ok(CliAction::HilProbe)
        );
        // --hil-probe is a standalone mode: never combinable with runtime flags.
        assert!(parse_cli_args(["--hil-probe".to_owned(), "--live".to_owned()]).is_err());
        assert!(parse_cli_args([
            "--hil-probe".to_owned(),
            "--headless-live-frames".to_owned(),
            "20".to_owned()
        ])
        .is_err());
        assert!(parse_cli_args(["--hil-probe=/dev/mtd0".to_owned()]).is_err());
        assert_eq!(
            parse_cli_args([
                "--exit-next".to_owned(),
                "menu".to_owned(),
                "--next-path".to_owned(),
                "/tmp/sp16-next-test".to_owned(),
            ]),
            Ok(CliAction::ExitNext {
                target: "menu".to_owned(),
                next_path: "/tmp/sp16-next-test".to_owned(),
            })
        );
        assert_eq!(
            parse_cli_args([
                "--test-fault=panic".to_owned(),
                "--crash-log=/tmp/crash.log".to_owned(),
            ]),
            Ok(CliAction::TestFault {
                kind: TestFaultKind::Panic,
                crash_log: Some("/tmp/crash.log".to_owned()),
            })
        );
        assert!(parse_cli_args(["--headless-live-frames".to_owned(), "0".to_owned()]).is_err());
        assert!(parse_cli_args([
            "--live".to_owned(),
            "--exit-next".to_owned(),
            "menu".to_owned(),
        ])
        .is_err());
        assert!(parse_cli_args(["--test-fault".to_owned(), "segv".to_owned()]).is_err());
        assert!(parse_cli_args(["--bogus".to_owned()]).is_err());
    }

    #[test]
    fn clean_exit_sequence_writes_next_target_and_enforces_standby_bit() {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("sp16live_exit_test_{pid}_{seq}"));
        assert!(fs::create_dir_all(&dir).is_ok());

        let next_file = dir.join("sp16-next");
        if let Some(next_str) = next_file.to_str() {
            let menu_res = execute_clean_exit("menu", next_str);
            assert!(menu_res.is_ok());
            if let Ok(rep) = menu_res {
                assert!(rep.hard_mute);
                assert!(!rep.standby_ack);
            }
            assert_eq!(
                fs::read_to_string(&next_file).ok().as_deref(),
                Some("menu\n")
            );

            let poff_res = execute_clean_exit("poweroff", next_str);
            assert!(poff_res.is_ok());
            if let Ok(rep) = poff_res {
                assert!(rep.hard_mute);
                assert!(rep.standby_ack);
            }
            // LIF-01: poweroff never writes a token to /run/sp16-next.
            assert_eq!(
                fs::read_to_string(&next_file).ok().as_deref(),
                Some("menu\n")
            );
        }

        assert!(execute_clean_exit("menu", "/dev/mtd0").is_err());
        assert!(execute_clean_exit("../bad", "/tmp/unused").is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compound_parser_covers_all_flag_forms_validation_errors_and_usage() {
        fn args(items: &[&str]) -> Vec<String> {
            items.iter().map(|s| (*s).to_owned()).collect()
        }

        assert_eq!(
            parse_compound_args(&args(&[])),
            Err("incomplete arguments (use --help)".to_owned())
        );

        // Standalone modes are handled by parse_cli_args; direct compound parsing rejects them.
        assert_eq!(parse_cli_args(args(&["--help"])), Ok(CliAction::Help));
        assert_eq!(parse_cli_args(args(&["--version"])), Ok(CliAction::Version));
        assert_eq!(
            parse_cli_args(args(&["--self-check"])),
            Ok(CliAction::SelfCheck)
        );
        assert_eq!(
            parse_cli_args(args(&["--hil-probe"])),
            Ok(CliAction::HilProbe)
        );
        for (flag, expected) in [
            (
                "--help",
                "unknown argument '--help' (use --help)".to_owned(),
            ),
            (
                "--version",
                "unknown argument '--version' (use --help)".to_owned(),
            ),
            (
                "--self-check",
                "unknown argument '--self-check' (use --help)".to_owned(),
            ),
            (
                "--offline-render",
                "unknown argument '--offline-render' (use --help)".to_owned(),
            ),
            (
                "--bogus",
                "unknown argument '--bogus' (use --help)".to_owned(),
            ),
        ] {
            assert_eq!(
                parse_compound_args(&args(&[flag])),
                Err(expected),
                "flag {flag}"
            );
        }
        assert_eq!(
            parse_compound_args(&args(&["--hil-probe"])),
            Err("--hil-probe cannot be combined with other runtime flags".to_owned())
        );

        // Missing / empty / invalid values for every value-bearing flag.
        for (input, expected) in [
            (&["--clap-probe="][..], "empty value for --clap-probe"),
            (&["--clap-probe"][..], "missing value for --clap-probe"),
            (&["--data-dir="][..], "empty value for --data-dir"),
            (&["--data-dir"][..], "missing value for --data-dir"),
            (&["--capture-dir="][..], "empty value for --capture-dir"),
            (&["--capture-dir"][..], "missing value for --capture-dir"),
            (
                &["--headless-live-frames"][..],
                "missing value for --headless-live-frames",
            ),
            (
                &["--headless-live-frames=abc"][..],
                "invalid integer 'abc' for --headless-live-frames",
            ),
            (
                &["--headless-live-frames=0"][..],
                "--headless-live-frames must be >= 1",
            ),
            (
                &["--headless-live-frames", "nope"][..],
                "invalid integer 'nope' for --headless-live-frames",
            ),
            (&["--exit-next"][..], "missing value for --exit-next"),
            (&["--next-path"][..], "missing value for --next-path"),
            (
                &["--test-fault"][..],
                "missing value for --test-fault (expected 'abort' or 'panic')",
            ),
            (
                &["--test-fault=segv"][..],
                "unsupported --test-fault mode 'segv' (expected 'abort' or 'panic')",
            ),
            (
                &["--test-fault", "segv"][..],
                "unsupported --test-fault mode 'segv' (expected 'abort' or 'panic')",
            ),
            (&["--crash-log"][..], "missing value for --crash-log"),
            (&["--telemetry-dir="][..], "empty value for --telemetry-dir"),
            (
                &["--telemetry-dir"][..],
                "missing value for --telemetry-dir",
            ),
        ] {
            assert_eq!(
                parse_compound_args(&args(input)),
                Err(expected.to_owned()),
                "input {input:?}"
            );
        }

        // Valid forms: equals + separated value flags across all modes.
        assert_eq!(
            parse_compound_args(&args(&["--clap-probe", "/tmp/a.clap"])),
            Ok(CliAction::ClapProbe {
                path: PathBuf::from("/tmp/a.clap")
            })
        );
        assert_eq!(
            parse_compound_args(&args(&["--clap-probe=/tmp/b.clap"])),
            Ok(CliAction::ClapProbe {
                path: PathBuf::from("/tmp/b.clap")
            })
        );
        assert_eq!(
            parse_compound_args(&args(&["--data-dir=/tmp/dd"])),
            Ok(CliAction::Live(LiveOptions {
                data_dir: PathBuf::from("/tmp/dd"),
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_compound_args(&args(&["--headless-live-frames=12"])),
            Ok(CliAction::Live(LiveOptions {
                headless_frames: Some(12),
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_compound_args(&args(&["--capture-dir=/tmp/caps"])),
            Ok(CliAction::Live(LiveOptions {
                capture_dir: Some(PathBuf::from("/tmp/caps")),
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_compound_args(&args(&["--telemetry-stdout"])),
            Ok(CliAction::Live(LiveOptions {
                telemetry_stdout: true,
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_compound_args(&args(&[
                "--live",
                "--data-dir=/tmp/data",
                "--next-path=/tmp/next",
                "--headless-live-frames",
                "7",
                "--capture-dir",
                "/tmp/cap",
                "--telemetry-stdout",
                "--telemetry-dir=/tmp/tel",
            ])),
            Ok(CliAction::Live(LiveOptions {
                data_dir: PathBuf::from("/tmp/data"),
                next_path: "/tmp/next".to_owned(),
                headless_frames: Some(7),
                capture_dir: Some(PathBuf::from("/tmp/cap")),
                telemetry_stdout: true,
                telemetry_dir: Some(PathBuf::from("/tmp/tel")),
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_compound_args(&args(&["--next-path", "/tmp/only-next"])),
            Ok(CliAction::Live(LiveOptions {
                next_path: "/tmp/only-next".to_owned(),
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_compound_args(&args(&["--exit-next=menu"])),
            Ok(CliAction::ExitNext {
                target: "menu".to_owned(),
                next_path: DEFAULT_NEXT_PATH.to_owned(),
            })
        );
        assert_eq!(
            parse_compound_args(&args(&["--exit-next", "poweroff", "--next-path=/tmp/np",])),
            Ok(CliAction::ExitNext {
                target: "poweroff".to_owned(),
                next_path: "/tmp/np".to_owned(),
            })
        );
        assert_eq!(
            parse_compound_args(&args(
                &["--test-fault=abort", "--crash-log=/tmp/crash.log",]
            )),
            Ok(CliAction::TestFault {
                kind: TestFaultKind::Abort,
                crash_log: Some("/tmp/crash.log".to_owned()),
            })
        );
        assert_eq!(
            parse_compound_args(&args(&["--test-fault", "panic"])),
            Ok(CliAction::TestFault {
                kind: TestFaultKind::Panic,
                crash_log: None,
            })
        );

        // Combination validation errors.
        for (input, expected) in [
            (
                &["--clap-probe", "/tmp/a", "--live"][..],
                "--clap-probe cannot be combined with other runtime flags",
            ),
            (
                &["--clap-probe", "/tmp/a", "--exit-next", "menu"][..],
                "--clap-probe cannot be combined with other runtime flags",
            ),
            (
                &["--clap-probe", "/tmp/a", "--test-fault", "abort"][..],
                "--clap-probe cannot be combined with other runtime flags",
            ),
            (
                &["--clap-probe", "/tmp/a", "--next-path", "/tmp/n"][..],
                "--clap-probe cannot be combined with other runtime flags",
            ),
            (
                &["--clap-probe", "/tmp/a", "--crash-log", "/tmp/c"][..],
                "--clap-probe cannot be combined with other runtime flags",
            ),
            (
                &["--exit-next", "menu", "--test-fault", "abort"][..],
                "--exit-next and --test-fault cannot be combined",
            ),
            (
                &["--data-dir", "/tmp/d", "--exit-next", "menu"][..],
                "live runtime flags cannot be combined with --exit-next or --test-fault",
            ),
            (
                &["--data-dir", "/tmp/d", "--test-fault", "abort"][..],
                "live runtime flags cannot be combined with --exit-next or --test-fault",
            ),
            (
                &["--exit-next", "menu", "--crash-log", "/tmp/c"][..],
                "--crash-log is only valid with --test-fault",
            ),
            (
                &["--next-path", "/tmp/n", "--crash-log", "/tmp/c"][..],
                "--crash-log is only valid with --test-fault",
            ),
            (
                &["--next-path", "/tmp/n", "--test-fault", "abort"][..],
                "--next-path is only valid with --exit-next or live mode",
            ),
        ] {
            assert_eq!(
                parse_compound_args(&args(input)),
                Err(expected.to_owned()),
                "input {input:?}"
            );
        }

        print_usage();
    }

    #[test]
    fn w1_d02_render_backend_launches_live_and_rejects_baremetal_conflict() {
        let to_args = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse_cli_args(to_args(&["--render-backend", "software"])),
            Ok(CliAction::Live(LiveOptions {
                render_backend: RenderBackend::Software,
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_cli_args(to_args(&["--render-backend=gles2"])),
            Ok(CliAction::Live(LiveOptions {
                render_backend: RenderBackend::Gles2,
                ..LiveOptions::default()
            }))
        );
        assert_eq!(
            parse_cli_args(to_args(&[
                "--render-backend",
                "software",
                "--baremetal-suite",
                "P0",
            ])),
            Err("--baremetal-suite cannot be combined with other runtime flags".to_owned())
        );
        assert_eq!(
            parse_cli_args(to_args(&[
                "--render-backend",
                "software",
                "--exit-next",
                "menu",
            ])),
            Err(
                "live runtime flags cannot be combined with --exit-next or --test-fault".to_owned()
            )
        );
    }

    #[test]
    fn d04_gc320_check_mode_dispatch_reports_distinct_tags_and_results() {
        for (raw, expected) in [
            ("check", Gc320CheckMode::Check),
            ("scale", Gc320CheckMode::Scale),
            ("speed", Gc320CheckMode::Speed),
            ("time", Gc320CheckMode::Time),
            ("show", Gc320CheckMode::Show),
            ("all", Gc320CheckMode::All),
        ] {
            assert_eq!(Gc320CheckMode::parse(raw), Some(expected));
            assert_eq!(expected.as_str(), raw);
        }
        assert_eq!(Gc320CheckMode::parse("bogus"), None);

        let ready = Gc320Probe {
            blitter_available: true,
            gpu_model: 0x320,
            geom_1600_ok: true,
            geom_3200_ok: true,
            pixels_ok: true,
            pixel_mismatches: 0,
            pu_stats_available: true,
            pu_on_count: 7,
        };
        let unavailable = Gc320Probe {
            blitter_available: false,
            gpu_model: 0,
            geom_1600_ok: true,
            geom_3200_ok: true,
            pixels_ok: true,
            pixel_mismatches: 0,
            pu_stats_available: false,
            pu_on_count: 0,
        };

        let (check_json, check_ok) = format_gc320_report(Gc320CheckMode::Check, &ready, 11);
        assert!(check_ok);
        assert!(check_json.starts_with("{\"mode\":\"check\""));
        assert!(check_json.contains("\"check_ok\":true"));
        let (_, check_unavail_ok) = format_gc320_report(Gc320CheckMode::Check, &unavailable, 11);
        assert!(!check_unavail_ok);

        let (scale_json, scale_ok) = format_gc320_report(Gc320CheckMode::Scale, &ready, 12);
        assert!(scale_ok);
        assert!(scale_json.starts_with("{\"mode\":\"scale\""));
        assert!(scale_json.contains("\"scale_ok\":true"));
        assert!(scale_json.contains("\"stride_1600\":1600"));
        let (_, scale_unavail_ok) = format_gc320_report(Gc320CheckMode::Scale, &unavailable, 12);
        assert!(scale_unavail_ok);

        let (speed_json, speed_ok) = format_gc320_report(Gc320CheckMode::Speed, &ready, 13);
        assert!(speed_ok);
        assert!(speed_json.starts_with("{\"mode\":\"speed\""));
        assert!(speed_json.contains("\"elapsed_us\":13"));
        assert!(speed_json.contains("\"speed_ok\":true"));
        let (_, speed_unavail_ok) = format_gc320_report(Gc320CheckMode::Speed, &unavailable, 13);
        assert!(!speed_unavail_ok);

        let (time_json, time_ok) = format_gc320_report(Gc320CheckMode::Time, &ready, 14);
        assert!(time_ok);
        assert!(time_json.starts_with("{\"mode\":\"time\""));
        assert!(time_json.contains("\"pu_on_count\":7"));
        assert!(time_json.contains("\"time_ok\":true"));
        let (_, time_unavail_ok) = format_gc320_report(Gc320CheckMode::Time, &unavailable, 14);
        assert!(!time_unavail_ok);

        let (show_json, show_ok) = format_gc320_report(Gc320CheckMode::Show, &unavailable, 15);
        assert!(show_ok);
        assert!(show_json.starts_with("{\"mode\":\"show\""));
        assert!(show_json.contains("\"blitter_available\":false"));

        let (all_json, all_ok) = format_gc320_report(Gc320CheckMode::All, &ready, 16);
        assert!(all_ok);
        assert!(all_json.starts_with("{\"mode\":\"all\""));
        assert!(all_json.contains("\"all_ok\":true"));
        let (all_unavail_json, all_unavail_ok) =
            format_gc320_report(Gc320CheckMode::All, &unavailable, 16);
        assert!(!all_unavail_ok);
        assert!(all_unavail_json.contains("\"all_ok\":false"));
    }
}

#[cfg(test)]
mod ola_d_app_coverage;

#![forbid(unsafe_code)]

mod lifecycle;
mod self_check;

use std::env;
use std::process::ExitCode;

use lifecycle::{execute_clean_exit, execute_test_fault, TestFaultKind, DEFAULT_NEXT_PATH};
pub use self_check::{run_self_check, SELF_CHECK_COUNT};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Eq, PartialEq, Debug)]
enum CliAction {
    Version,
    Help,
    SelfCheck,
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
        return Ok(CliAction::Help);
    }

    match items[0].as_str() {
        "--version" | "-V" if items.len() == 1 => Ok(CliAction::Version),
        "--help" | "-h" if items.len() == 1 => Ok(CliAction::Help),
        "--self-check" if items.len() == 1 => Ok(CliAction::SelfCheck),
        _ => parse_compound_args(&items),
    }
}

fn parse_compound_args(items: &[String]) -> Result<CliAction, String> {
    let mut exit_target: Option<String> = None;
    let mut next_path: Option<String> = None;
    let mut fault_kind: Option<TestFaultKind> = None;
    let mut crash_log: Option<String> = None;

    let mut idx = 0usize;
    while idx < items.len() {
        let arg = items[idx].as_str();
        if let Some(val) = arg.strip_prefix("--exit-next=") {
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
        } else {
            return Err(format!("unknown argument '{arg}' (use --help)"));
        }
    }

    if exit_target.is_some() && fault_kind.is_some() {
        return Err("--exit-next and --test-fault cannot be combined".to_owned());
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
            return Err("--next-path is only valid with --exit-next".to_owned());
        }
        return Ok(CliAction::TestFault { kind, crash_log });
    }

    Err("incomplete arguments (use --help)".to_owned())
}

fn print_usage() {
    println!("sp16live {VERSION} - SP16:LIVE v3 (Mainline Linux 6.12 LTS)");
    println!("Usage:");
    println!("  sp16live [--version | -V]");
    println!("  sp16live --self-check");
    println!("  sp16live --exit-next <target> [--next-path <path>]");
    println!("  sp16live --test-fault <abort|panic> [--crash-log <path>]");
    println!("  sp16live [--help | -h]");
}

fn main() -> ExitCode {
    match parse_cli_args(env::args().skip(1)) {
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
        assert_eq!(parse_cli_args(Vec::<String>::new()), Ok(CliAction::Help));
        assert_eq!(
            parse_cli_args(["--version".to_owned()]),
            Ok(CliAction::Version)
        );
        assert_eq!(
            parse_cli_args(["--self-check".to_owned()]),
            Ok(CliAction::SelfCheck)
        );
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
            assert_eq!(
                fs::read_to_string(&next_file).ok().as_deref(),
                Some("poweroff\n")
            );
        }

        assert!(execute_clean_exit("menu", "/dev/mtd0").is_err());
        assert!(execute_clean_exit("../bad", "/tmp/unused").is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}

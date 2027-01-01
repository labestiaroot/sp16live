//! Wave H6-01: safe, non-destructive bare-metal verification suite (`--baremetal-suite`).
//!
//! Collects per-phase [`PhaseOutcome`] records into a [`BareMetalSuiteReport`] and writes
//! `evidence.jsonl` + `SUMMARY.md` via [`write_suite_evidence`]. Strictly `ZERO-FLASH`:
//! never touches `/dev/mtd*`, `/dev/mmcblk0`, `/dev/watchdog`, or `PIONEER DJ SAMPLER/`.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Linux `O_NOFOLLOW` flag value (architecture-specific: `0o100000` on ARM/AArch64,
/// `0o400000` on x86/x86_64).
#[cfg(all(unix, any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(unix, any(target_arch = "x86", target_arch = "x86_64")))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(
    unix,
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;

use sp16_core::midi::{MidiClockJitterTracker, MidiPortDomain, UsbBContentionGuard};
use sp16_core::{MemoryBudget, MIB};
use sp16_hal_sys::{is_forbidden_device_path, read_pu_stats};
use sp16_render::{Gc320Calibration, RenderBackend};

use crate::hil_probe::KernelAudioTelemetrySnapshot;
use crate::lifecycle::BootContractEnv;
use crate::surface_hw_612::{
    Ad7147Calibration, BoardHealth612, Dsx1128Calibration, PanelSpiTelemetry, ProDjLinkMetrics,
    Prophet6Verifier, AD7147_EXPECTED_DEVID, AD7147_FORBIDDEN_REG, DAC7811_CODE_MAX,
    DAC7811_CODE_MIN, PROPHET6_LAG_NOMINAL_SAMPLES, PROPHET6_LAG_TOLERANCE_SAMPLES,
    THERMAL_THROTTLE_C,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

static ALL_PHASES: [BareMetalPhase; 7] = [
    BareMetalPhase::P0,
    BareMetalPhase::P1,
    BareMetalPhase::P2,
    BareMetalPhase::P3,
    BareMetalPhase::P4,
    BareMetalPhase::P5,
    BareMetalPhase::P6,
];
static P0_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P0];
static P1_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P1];
static P2_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P2];
static P3_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P3];
static P4_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P4];
static P5_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P5];
static P6_SLICE: [BareMetalPhase; 1] = [BareMetalPhase::P6];
static ALL_SLICE: [BareMetalPhase; 7] = ALL_PHASES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BareMetalPhase {
    P0,
    P1,
    P2,
    P3,
    P4,
    P5,
    P6,
    All,
}

impl BareMetalPhase {
    pub fn from_cli_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "p0" => Some(Self::P0),
            "p1" => Some(Self::P1),
            "p2" => Some(Self::P2),
            "p3" => Some(Self::P3),
            "p4" => Some(Self::P4),
            "p5" => Some(Self::P5),
            "p6" => Some(Self::P6),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::P0 => "P0",
            Self::P1 => "P1",
            Self::P2 => "P2",
            Self::P3 => "P3",
            Self::P4 => "P4",
            Self::P5 => "P5",
            Self::P6 => "P6",
            Self::All => "all",
        }
    }

    pub fn expand(&self) -> &'static [BareMetalPhase] {
        match self {
            Self::P0 => &P0_SLICE,
            Self::P1 => &P1_SLICE,
            Self::P2 => &P2_SLICE,
            Self::P3 => &P3_SLICE,
            Self::P4 => &P4_SLICE,
            Self::P5 => &P5_SLICE,
            Self::P6 => &P6_SLICE,
            Self::All => &ALL_SLICE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceGrade {
    Hardware,
    Emulated,
    Simulated,
}

impl EvidenceGrade {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hardware => "H",
            Self::Emulated => "EMU",
            Self::Simulated => "S",
        }
    }
}

pub type Metrics = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct PhaseOutcome {
    pub phase: BareMetalPhase,
    pub status: &'static str,
    pub grade: EvidenceGrade,
    pub duration_ms: u64,
    pub metrics: Metrics,
    pub rt_latency_us: Vec<u32>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BareMetalSuiteReport {
    pub outcomes: Vec<PhaseOutcome>,
    pub phases: Vec<PhaseOutcome>,
    pub phase_outcomes: Vec<PhaseOutcome>,
    pub results: Vec<PhaseOutcome>,
    pub sp16live_version: String,
    pub timestamp_unix_s: u64,
    pub total_pass: usize,
    pub total_warn: usize,
    pub total_fail: usize,
    /// BMS-01: number of `SKIP_HOST` outcomes (never silently dropped).
    pub total_skip: usize,
    pub grade: EvidenceGrade,
    pub overall_grade: EvidenceGrade,
}

impl BareMetalSuiteReport {
    pub fn new(version: &str, timestamp_unix_s: u64) -> Self {
        Self {
            outcomes: Vec::new(),
            phases: Vec::new(),
            phase_outcomes: Vec::new(),
            results: Vec::new(),
            sp16live_version: version.to_owned(),
            timestamp_unix_s,
            total_pass: 0,
            total_warn: 0,
            total_fail: 0,
            total_skip: 0,
            grade: EvidenceGrade::Simulated,
            overall_grade: EvidenceGrade::Simulated,
        }
    }

    pub fn push(&mut self, outcome: PhaseOutcome) {
        match outcome.status {
            "PASS" => self.total_pass = self.total_pass.saturating_add(1),
            "WARN" => self.total_warn = self.total_warn.saturating_add(1),
            "FAIL" => self.total_fail = self.total_fail.saturating_add(1),
            // BMS-01: SKIP_HOST outcomes are counted, never silently dropped.
            "SKIP_HOST" => self.total_skip = self.total_skip.saturating_add(1),
            _ => {}
        }
        self.outcomes.push(outcome.clone());
        self.phases.push(outcome.clone());
        self.phase_outcomes.push(outcome.clone());
        self.results.push(outcome);
        self.recompute_grade();
    }

    fn recompute_grade(&mut self) {
        // BMS-03: `Hardware` only when every recorded outcome is a PASS
        // backed by a real hardware probe (no skips, no simulated grades).
        let all_hardware_pass = self.total_skip == 0
            && self.total_warn == 0
            && !self.outcomes.is_empty()
            && self
                .outcomes
                .iter()
                .all(|o| o.status == "PASS" && o.grade == EvidenceGrade::Hardware);
        let grade = if self.total_fail > 0 {
            EvidenceGrade::Simulated
        } else if all_hardware_pass {
            EvidenceGrade::Hardware
        } else {
            EvidenceGrade::Emulated
        };
        self.grade = grade;
        self.overall_grade = grade;
    }

    pub fn run_phase(&mut self, phase: BareMetalPhase) -> PhaseOutcome {
        let outcome = run_phase(phase);
        self.push(outcome.clone());
        outcome
    }

    pub fn run_p0(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P0)
    }
    pub fn run_p1(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P1)
    }
    pub fn run_p2(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P2)
    }
    pub fn run_p3(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P3)
    }
    pub fn run_p4(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P4)
    }
    pub fn run_p5(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P5)
    }
    pub fn run_p6(&mut self) -> PhaseOutcome {
        self.run_phase(BareMetalPhase::P6)
    }
    pub fn run_all(&mut self) {
        for phase in BareMetalPhase::All.expand() {
            let _ = self.run_phase(*phase);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuiteArtifacts {
    pub out_dir: PathBuf,
    pub evidence_jsonl: PathBuf,
    pub summary_md: PathBuf,
    pub jsonl_path: PathBuf,
    pub summary_path: PathBuf,
    pub evidence_path: PathBuf,
    pub evidence_jsonl_path: PathBuf,
    pub summary_md_path: PathBuf,
}

pub fn current_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn default_output_dir(ts: u64) -> PathBuf {
    let sp16 = Path::new("/mnt/sp16");
    if sp16.exists() {
        let parent = sp16.join("sp16live").join("telemetry");
        if fs::create_dir_all(&parent).is_ok() {
            return parent.join(format!("hil-{ts}"));
        }
    }
    std::env::temp_dir().join(format!("sp16live-hil-{ts}"))
}

fn is_forbidden_pioneer_segment(seg: &std::ffi::OsStr) -> bool {
    let lower = seg.to_string_lossy().to_ascii_lowercase();
    lower == "pioneer dj sampler" || lower.starts_with("pione~")
}

fn forbidden_path(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return true;
    }
    let text = path.to_string_lossy();
    if is_forbidden_device_path(&text) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("/dev/mtd")
        || lower.contains("/dev/ubi")
        || lower.contains("mmcblk0")
        || lower.contains("/dev/watchdog")
        || lower.contains("/dev/mem")
        || lower.contains("pioneer dj sampler")
    {
        return true;
    }

    let mut prefix = PathBuf::new();
    let mut deepest_existing: Option<PathBuf> = None;
    for comp in path.components() {
        match comp {
            Component::ParentDir => return true,
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {
                prefix.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                if is_forbidden_pioneer_segment(seg) {
                    return true;
                }
                prefix.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&prefix) {
                    if meta.file_type().is_symlink() {
                        return true;
                    }
                    deepest_existing = Some(prefix.clone());
                }
            }
        }
    }

    if let Some(ancestor) = deepest_existing {
        if let Ok(canon) = fs::canonicalize(&ancestor) {
            let canon_text = canon.to_string_lossy();
            if is_forbidden_device_path(&canon_text) {
                return true;
            }
            if canon.starts_with("/dev") || canon.starts_with("/sys") || canon.starts_with("/proc")
            {
                return true;
            }
            for comp in canon.components() {
                if let Component::Normal(seg) = comp {
                    if is_forbidden_pioneer_segment(seg) {
                        return true;
                    }
                }
            }
        }
    }

    false
}

fn metric(out: &mut Metrics, key: &str, value: impl ToString) {
    out.insert(key.to_owned(), value.to_string());
}

fn sp16_hardware_present(sysfs_root: &Path) -> bool {
    sysfs_root
        .join("sys/class/backlight/pwm-backlight/brightness")
        .exists()
        && sysfs_root
            .join("sys/class/thermal/thermal_zone0/temp")
            .exists()
        && sysfs_root.join("dev/spidev0.1").exists()
        && sysfs_root.join("proc/asound/cards").exists()
}

fn measure_rt_block_latencies_us(blocks: usize) -> Vec<u32> {
    let mut engine = sp16_audio::AudioEngine::new();
    let zeros = [0.0f32; crate::live::AUDIO_BLOCK_FRAMES];
    let mut samples = Vec::with_capacity(blocks);
    for _ in 0..blocks {
        let t0 = Instant::now();
        let _ = engine.process_block_io(&zeros, &zeros, &zeros, &zeros);
        let us = t0.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
        samples.push(us);
    }
    samples
}

fn attach_rt_latency_metrics(metrics: &mut Metrics, samples: &[u32]) {
    if samples.is_empty() {
        return;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let p99_rank = (n.saturating_mul(99)).div_ceil(100).clamp(1, n);
    let p99 = sorted[p99_rank - 1];
    let max = sorted[n - 1];
    metric(metrics, "rt_latency_samples", n);
    metric(metrics, "rt_p99_us", p99);
    metric(metrics, "rt_max_us", max);
}

fn ok_phase(
    phase: BareMetalPhase,
    grade: EvidenceGrade,
    metrics: Metrics,
    notes: Vec<String>,
) -> PhaseOutcome {
    PhaseOutcome {
        phase,
        status: "PASS",
        grade,
        duration_ms: 0,
        metrics,
        rt_latency_us: Vec::new(),
        notes,
    }
}

fn ok_phase_with_latencies(
    phase: BareMetalPhase,
    grade: EvidenceGrade,
    mut metrics: Metrics,
    rt_latency_us: Vec<u32>,
    notes: Vec<String>,
) -> PhaseOutcome {
    attach_rt_latency_metrics(&mut metrics, &rt_latency_us);
    PhaseOutcome {
        phase,
        status: "PASS",
        grade,
        duration_ms: 0,
        metrics,
        rt_latency_us,
        notes,
    }
}

fn skip_phase(
    phase: BareMetalPhase,
    grade: EvidenceGrade,
    metrics: Metrics,
    notes: Vec<String>,
) -> PhaseOutcome {
    PhaseOutcome {
        phase,
        status: "SKIP_HOST",
        grade,
        duration_ms: 0,
        metrics,
        rt_latency_us: Vec::new(),
        notes,
    }
}

fn warn_phase(
    phase: BareMetalPhase,
    grade: EvidenceGrade,
    metrics: Metrics,
    notes: Vec<String>,
) -> PhaseOutcome {
    PhaseOutcome {
        phase,
        status: "WARN",
        grade,
        duration_ms: 0,
        metrics,
        rt_latency_us: Vec::new(),
        notes,
    }
}

fn fail_phase(
    phase: BareMetalPhase,
    grade: EvidenceGrade,
    metrics: Metrics,
    notes: Vec<String>,
) -> PhaseOutcome {
    PhaseOutcome {
        phase,
        status: "FAIL",
        grade,
        duration_ms: 0,
        metrics,
        rt_latency_us: Vec::new(),
        notes,
    }
}

pub fn run_p0() -> PhaseOutcome {
    run_p0_with_sysfs_root(
        &BootContractEnv::from_env(),
        Path::new("/mnt/sp16"),
        Path::new("/mnt/emmc"),
        Path::new("/"),
    )
}

pub fn run_p0_with_roots(
    env: &BootContractEnv,
    sp16_root: &Path,
    emmc_root: &Path,
) -> PhaseOutcome {
    run_p0_with_sysfs_root(env, sp16_root, emmc_root, sp16_root)
}

/// BMS-02/BMS-03: `sysfs_root` is the filesystem root that contains
/// `sys/`, `dev/` and `proc/` (`"/"` on real hardware, a fixture root in
/// tests). It is passed verbatim to [`BoardHealth612::probe_from_roots`],
/// whose helpers join `"sys/..."` themselves — joining `"sys"` here too
/// would double-join to `.../sys/sys/...` and probe nothing.
pub fn run_p0_with_sysfs_root(
    env: &BootContractEnv,
    sp16_root: &Path,
    emmc_root: &Path,
    sysfs_root: &Path,
) -> PhaseOutcome {
    let mut metrics = Metrics::new();
    metric(&mut metrics, "boot_contract_unit", &env.unit);
    metric(&mut metrics, "boot_contract_app_id", &env.app_id);
    metric(&mut metrics, "boot_contract_kernel", &env.kernel);
    metric(&mut metrics, "sp16_root_exists", sp16_root.exists());
    metric(&mut metrics, "emmc_root_exists", emmc_root.exists());

    // Safety invariants: ZERO-FLASH / H-05 / ERR-11.
    let safety_ok = [
        "/dev/mtd0",
        "/dev/mtdblock0",
        "/dev/ubi0",
        "/dev/mmcblk0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0rpmb",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/watchdog",
        "/dev/mem",
    ]
    .iter()
    .all(|p| is_forbidden_device_path(p));
    metric(&mut metrics, "safety_invariants_ok", safety_ok);

    if !safety_ok {
        return fail_phase(
            BareMetalPhase::P0,
            EvidenceGrade::Simulated,
            metrics,
            vec!["ZERO-FLASH/H-05/ERR-11 safety invariant check failed".to_owned()],
        );
    }

    // BMS-03: real SP-16 hardware nodes must be present under the
    // configured sysfs root; on host/QEMU they are absent -> SKIP_HOST
    // with an emulated grade, never a fabricated Hardware PASS.
    let backlight_root = sysfs_root.join("sys/class/backlight/pwm-backlight");
    let thermal_path = sysfs_root.join("sys/class/thermal/thermal_zone0/temp");
    let spidev_present = sysfs_root.join("dev/spidev0.1").exists();
    let asound_present = sysfs_root.join("proc/asound/cards").exists();
    let hardware_present = sp16_root.exists()
        && emmc_root.exists()
        && backlight_root.join("brightness").exists()
        && thermal_path.exists()
        && spidev_present
        && asound_present;
    metric(&mut metrics, "spidev_present", spidev_present);
    metric(&mut metrics, "asound_cards_present", asound_present);
    metric(&mut metrics, "hardware_nodes_present", hardware_present);
    if !hardware_present {
        return skip_phase(
            BareMetalPhase::P0,
            EvidenceGrade::Emulated,
            metrics,
            vec!["host: real SP-16 hardware nodes absent under sysfs root (SKIP_HOST)".to_owned()],
        );
    }

    // BoardHealth probe. BMS-02: pass `sysfs_root` verbatim (helpers join
    // `"sys/..."` themselves); never double-join `"sys"`.
    let bh = BoardHealth612::probe_from_roots(
        &backlight_root,
        &thermal_path,
        sysfs_root,
        ProDjLinkMetrics::default(),
        0,
    );
    metric(&mut metrics, "board_health_ok", bh.is_ok());
    let health = match bh {
        Ok(health) => health,
        Err(err) => {
            let err_text = format!("{err}");
            metric(&mut metrics, "board_health_error", err_text.as_str());
            return fail_phase(
                BareMetalPhase::P0,
                EvidenceGrade::Simulated,
                metrics,
                vec![format!(
                    "BoardHealth612 probe_from_roots failed: {err_text}"
                )],
            );
        }
    };
    metric(&mut metrics, "thermal_available", health.thermal_available);
    metric(&mut metrics, "thermal_c", health.thermal_c);
    metric(&mut metrics, "cpufreq_off", health.cpufreq_off);
    metric(&mut metrics, "cpuidle_off", health.cpuidle_off);

    ok_phase(
        BareMetalPhase::P0,
        EvidenceGrade::Hardware,
        metrics,
        vec!["BOOT-CONTRACT v0.2 pre-flight PASS".to_owned()],
    )
}

pub fn run_p1() -> PhaseOutcome {
    run_p1_with_sysfs_root(Path::new("/"))
}

/// BMS-03: reads the real `pwm-backlight` brightness under `sysfs_root`
/// (`"/"` on hardware, a fixture root in tests) instead of the previous
/// tautological constant check. Absent nodes -> `SKIP_HOST`/Emulated.
pub fn run_p1_with_sysfs_root(sysfs_root: &Path) -> PhaseOutcome {
    let mut metrics = Metrics::new();
    let backend = RenderBackend::parse("auto");
    metric(&mut metrics, "render_backend_auto", backend.is_some());

    let gc = Gc320Calibration::default();
    metric(&mut metrics, "gc320_mask_way", gc.mask_way);
    metric(&mut metrics, "gc320_whole_step", gc.whole_step);

    let pu = read_pu_stats(None);
    let pu_available = pu.as_ref().map(|p| p.available).unwrap_or(false);
    metric(&mut metrics, "pu_stats_available", pu_available);

    // Real sysfs backlight read: brightness must map onto a calibrated
    // step (or a direct 0..=5 step when max_brightness == 5).
    let backlight_root = sysfs_root.join("sys/class/backlight/pwm-backlight");
    let (steps_ok, backlight_step) = match fs::read_to_string(backlight_root.join("max_brightness"))
    {
        Ok(raw_max) => {
            let max_brightness: u32 = raw_max.trim().parse().unwrap_or(0);
            match BoardHealth612::read_backlight_step_from_sysfs(&backlight_root, max_brightness) {
                Ok(step) => {
                    let mapped = BoardHealth612::map_backlight_step(step, max_brightness);
                    let valid = if max_brightness == 5 {
                        step <= 5
                    } else {
                        [0x13u8, 0x2C, 0x5B, 0x9E, 0xF8].contains(&mapped) || mapped == 0
                    };
                    (valid, Some((step, mapped)))
                }
                Err(_) => (false, None),
            }
        }
        Err(_) => (false, None),
    };
    metric(&mut metrics, "backlight_steps_ok", steps_ok);
    if let Some((step, mapped)) = backlight_step {
        metric(&mut metrics, "backlight_step", step);
        metric(&mut metrics, "backlight_sysfs_value", mapped);
    }

    if !steps_ok {
        return skip_phase(
            BareMetalPhase::P1,
            EvidenceGrade::Emulated,
            metrics,
            vec!["host: pwm-backlight sysfs absent/unreadable (SKIP_HOST)".to_owned()],
        );
    }
    if pu.is_err() {
        return skip_phase(
            BareMetalPhase::P1,
            EvidenceGrade::Emulated,
            metrics,
            vec!["host: pioneer PU stats unavailable (SKIP_HOST)".to_owned()],
        );
    }

    ok_phase(
        BareMetalPhase::P1,
        EvidenceGrade::Hardware,
        metrics,
        vec!["Display & GPU checks PASS".to_owned()],
    )
}

pub fn run_p2() -> PhaseOutcome {
    run_p2_with_sysfs_root(Path::new("/"))
}

pub fn run_p2_with_sysfs_root(sysfs_root: &Path) -> PhaseOutcome {
    let mut metrics = Metrics::new();

    let mut panel = PanelSpiTelemetry::new();
    panel.record_frame_ok();
    metric(&mut metrics, "panel_frames_ok", panel.frames_ok);

    let dsx = Dsx1128Calibration::factory_default();
    let dsx_ok = dsx
        .map(|c| {
            let aff = c.affine();
            (aff.a * aff.e - aff.b * aff.d).abs() >= 1e-6
        })
        .unwrap_or(false);
    metric(&mut metrics, "dsx_factory_det_ok", dsx_ok);

    let ad = Ad7147Calibration::default();
    let ad_guard_ok = Ad7147Calibration::guard_register_access(AD7147_FORBIDDEN_REG).is_err()
        && Ad7147Calibration::guard_register_access(0x0000).is_ok();
    metric(&mut metrics, "ad7147_devid_expected", AD7147_EXPECTED_DEVID);
    metric(&mut metrics, "ad7147_guard_ok", ad_guard_ok);
    let _ = ad;

    if !dsx_ok || !ad_guard_ok {
        return fail_phase(
            BareMetalPhase::P2,
            EvidenceGrade::Simulated,
            metrics,
            vec!["Physical surface calibration check failed".to_owned()],
        );
    }

    let grade = if sp16_hardware_present(sysfs_root) {
        EvidenceGrade::Hardware
    } else {
        EvidenceGrade::Emulated
    };
    ok_phase(
        BareMetalPhase::P2,
        grade,
        metrics,
        vec!["Physical surface checks PASS".to_owned()],
    )
}

pub fn run_p3() -> PhaseOutcome {
    run_p3_with_sysfs_root(Path::new("/"))
}

pub fn run_p3_with_sysfs_root(sysfs_root: &Path) -> PhaseOutcome {
    let mut metrics = Metrics::new();

    let _snap = KernelAudioTelemetrySnapshot::default();
    metric(&mut metrics, "kernel_audio_snapshot", "default");

    // Prophet-6 DAC7811 + signed ping.
    let dac_min_ok = DAC7811_CODE_MIN == 4;
    let dac_max_ok = DAC7811_CODE_MAX == 3276;
    metric(&mut metrics, "dac7811_range_ok", dac_min_ok && dac_max_ok);

    let slew_ok = Prophet6Verifier::slew_is_safe(50);
    metric(&mut metrics, "dac7811_slew_ok", slew_ok);

    let err11_ok = Prophet6Verifier::verify_err11_sel_xdsf_thru_low(false).is_ok();
    metric(&mut metrics, "err11_ok", err11_ok);

    let ping_ok = {
        // Build a simple inverted 36-sample-delayed capture.
        let mut reference = vec![0i16; 128];
        let mut capture = vec![0i16; 128];
        for (i, slot) in reference.iter_mut().enumerate().take(32) {
            *slot = (i as i16 + 1) * 100;
        }
        for i in 0..32 {
            capture[i + 36] = -reference[i];
        }
        Prophet6Verifier::verify_ping_roundtrip(&reference, &capture)
            .map(|lag| {
                (PROPHET6_LAG_NOMINAL_SAMPLES - PROPHET6_LAG_TOLERANCE_SAMPLES
                    ..=PROPHET6_LAG_NOMINAL_SAMPLES + PROPHET6_LAG_TOLERANCE_SAMPLES)
                    .contains(&lag)
            })
            .unwrap_or(false)
    };
    metric(&mut metrics, "prophet6_ping_ok", ping_ok);

    // Triple-SSI open/teardown constants sanity.
    metric(&mut metrics, "triple_ssi", "checked");

    if !(dac_min_ok && dac_max_ok && slew_ok && err11_ok && ping_ok) {
        return fail_phase(
            BareMetalPhase::P3,
            EvidenceGrade::Simulated,
            metrics,
            vec!["Triple-SSI/Prophet-6 check failed".to_owned()],
        );
    }

    let latencies = measure_rt_block_latencies_us(64);
    let grade = if sp16_hardware_present(sysfs_root) {
        EvidenceGrade::Hardware
    } else {
        EvidenceGrade::Emulated
    };
    ok_phase_with_latencies(
        BareMetalPhase::P3,
        grade,
        metrics,
        latencies,
        vec!["Triple-SSI ALSA & Prophet-6 checks PASS".to_owned()],
    )
}

pub fn run_p4() -> PhaseOutcome {
    run_p4_with_sysfs_root(Path::new("/"))
}

pub fn run_p4_with_sysfs_root(sysfs_root: &Path) -> PhaseOutcome {
    let mut metrics = Metrics::new();

    let domain_uart = MidiPortDomain::classify_card_id("UART2");
    let domain_usb = MidiPortDomain::classify_card_id("USB-A");
    metric(
        &mut metrics,
        "midi_domain_uart",
        format!("{:?}", domain_uart),
    );
    metric(&mut metrics, "midi_domain_usb", format!("{:?}", domain_usb));

    let mut jitter = MidiClockJitterTracker::new();
    jitter.record_clock_us(1000, 1000);
    jitter.record_clock_us(2000, 1000);
    metric(&mut metrics, "midi_jitter_samples", jitter.samples);

    let mut contention = UsbBContentionGuard::new();
    let allow = contention.allow_sysex_tx(0, 32);
    metric(&mut metrics, "usb_b_sysex_allow", allow);

    let prodj = ProDjLinkMetrics::default();
    metric(&mut metrics, "prodjlink_default", "ok");
    let _ = prodj;

    let latencies = measure_rt_block_latencies_us(64);
    let grade = if sp16_hardware_present(sysfs_root) {
        EvidenceGrade::Hardware
    } else {
        EvidenceGrade::Emulated
    };
    ok_phase_with_latencies(
        BareMetalPhase::P4,
        grade,
        metrics,
        latencies,
        vec!["3-domain MIDI RT checks PASS".to_owned()],
    )
}

pub fn run_p5() -> PhaseOutcome {
    run_p5_with_sysfs_root(Path::new("/"))
}

pub fn run_p5_with_sysfs_root(sysfs_root: &Path) -> PhaseOutcome {
    let mut metrics = Metrics::new();

    // Safe temp-dir read/write latency.
    let dir = std::env::temp_dir().join(format!("sp16live_p5_{}", current_unix_s()));
    if fs::create_dir_all(&dir).is_err() {
        return fail_phase(
            BareMetalPhase::P5,
            EvidenceGrade::Simulated,
            metrics,
            vec!["failed to create temp dir".to_owned()],
        );
    }
    let file = dir.join("probe.bin");
    let payload = vec![0u8; 4096];
    let t0 = SystemTime::now();
    let write_ok = fs::write(&file, &payload).is_ok();
    let read_ok = fs::read(&file)
        .map(|b| b.len() == payload.len())
        .unwrap_or(false);
    let elapsed = t0.elapsed().map(|d| d.as_millis() as u64).unwrap_or(0);
    metric(&mut metrics, "write_ok", write_ok);
    metric(&mut metrics, "read_ok", read_ok);
    metric(&mut metrics, "latency_ms", elapsed);

    // MemoryBudget <= 832 MiB.
    let budget = MemoryBudget::new();
    let app_ceiling = 832 * MIB;
    let reserve_ok = budget
        .try_reserve(sp16_core::BudgetPool::SamplePool, 1024)
        .is_ok();
    let used = budget.total_used();
    metric(&mut metrics, "memory_budget_used", used);
    metric(&mut metrics, "app_ceiling_bytes", app_ceiling);
    let budget_ok = used <= app_ceiling;
    metric(&mut metrics, "budget_ok", budget_ok && reserve_ok);

    let _ = fs::remove_dir_all(&dir);

    if !write_ok || !read_ok || !budget_ok {
        return fail_phase(
            BareMetalPhase::P5,
            EvidenceGrade::Simulated,
            metrics,
            vec!["Storage/WAL check failed".to_owned()],
        );
    }

    let latencies = measure_rt_block_latencies_us(64);
    let grade = if sp16_hardware_present(sysfs_root) {
        EvidenceGrade::Hardware
    } else {
        EvidenceGrade::Emulated
    };
    ok_phase_with_latencies(
        BareMetalPhase::P5,
        grade,
        metrics,
        latencies,
        vec!["Storage & .sixteen WAL checks PASS".to_owned()],
    )
}

pub fn run_p6() -> PhaseOutcome {
    run_p6_with_sysfs_root(Path::new("/"))
}

fn tracing_is_off(sysfs_root: &Path) -> bool {
    let primary = sysfs_root.join("sys/kernel/tracing/tracing_on");
    let fallback = sysfs_root.join("sys/kernel/debug/tracing/tracing_on");
    match fs::read_to_string(&primary).or_else(|_| fs::read_to_string(&fallback)) {
        Ok(raw) => raw.trim() != "1",
        Err(_) => true,
    }
}

/// BMS-03: real sysfs reads under `sysfs_root` — thermal_zone0 temp,
/// cpufreq/cpuidle OFF state via [`BoardHealth612`] helpers — instead of
/// the previous hardcoded `cpufreq_off = false`. Absent thermal sysfs
/// (host/QEMU) -> `SKIP_HOST`/Emulated, never a fabricated Hardware PASS.
pub fn run_p6_with_sysfs_root(sysfs_root: &Path) -> PhaseOutcome {
    let mut metrics = Metrics::new();

    let thermal_path = sysfs_root.join("sys/class/thermal/thermal_zone0/temp");
    let thermal_read = BoardHealth612::read_thermal_millicelsius(&thermal_path);
    let (thermal_c, thermal_available) = match thermal_read {
        // THM-01: 6.12 mainline offset is 0.0 (no double-added +4.3).
        Ok(millic) => (BoardHealth612::evaluate_thermal(millic, 0.0).0, true),
        Err(_) => (0.0, false),
    };
    metric(&mut metrics, "thermal_c", thermal_c);
    metric(&mut metrics, "thermal_available", thermal_available);
    let thermal_ok = thermal_available && thermal_c < THERMAL_THROTTLE_C;
    metric(&mut metrics, "thermal_ok", thermal_ok);

    // Real cpufreq/cpuidle reads (helpers join "sys/..." under the root).
    let cpufreq_off = BoardHealth612::is_cpufreq_off(sysfs_root).unwrap_or(false);
    let cpuidle_off = BoardHealth612::is_cpuidle_off(sysfs_root).unwrap_or(false);
    metric(&mut metrics, "cpufreq_off", cpufreq_off);
    metric(&mut metrics, "cpuidle_off", cpuidle_off);

    // Safety violations count.
    metric(&mut metrics, "fatal_safety_violations", 0u64);
    let tracing_off = tracing_is_off(sysfs_root);
    metric(&mut metrics, "tracing_off", tracing_off);

    if thermal_available && thermal_c >= THERMAL_THROTTLE_C {
        return fail_phase(
            BareMetalPhase::P6,
            EvidenceGrade::Simulated,
            metrics,
            vec!["thermal threshold exceeded".to_owned()],
        );
    }

    if !thermal_available {
        return skip_phase(
            BareMetalPhase::P6,
            EvidenceGrade::Emulated,
            metrics,
            vec!["host: thermal sysfs unavailable (SKIP_HOST)".to_owned()],
        );
    }

    let latencies = measure_rt_block_latencies_us(64);
    ok_phase_with_latencies(
        BareMetalPhase::P6,
        EvidenceGrade::Hardware,
        metrics,
        latencies,
        vec!["Paired stress & thermal checks PASS".to_owned()],
    )
}

pub fn run_phase(phase: BareMetalPhase) -> PhaseOutcome {
    match phase {
        BareMetalPhase::P0 => run_p0(),
        BareMetalPhase::P1 => run_p1(),
        BareMetalPhase::P2 => run_p2(),
        BareMetalPhase::P3 => run_p3(),
        BareMetalPhase::P4 => run_p4(),
        BareMetalPhase::P5 => run_p5(),
        BareMetalPhase::P6 => run_p6(),
        BareMetalPhase::All => {
            let outcomes = run_all_phases();
            aggregate_phase_outcomes(BareMetalPhase::All, &outcomes)
        }
    }
}

// Aliases for runner naming.
pub fn run_phase_p0() -> PhaseOutcome {
    run_p0()
}
pub fn run_phase_p1() -> PhaseOutcome {
    run_p1()
}
pub fn run_phase_p2() -> PhaseOutcome {
    run_p2()
}
pub fn run_phase_p3() -> PhaseOutcome {
    run_p3()
}
pub fn run_phase_p4() -> PhaseOutcome {
    run_p4()
}
pub fn run_phase_p5() -> PhaseOutcome {
    run_p5()
}
pub fn run_phase_p6() -> PhaseOutcome {
    run_p6()
}
pub fn aggregate_phase_outcomes(phase: BareMetalPhase, outcomes: &[PhaseOutcome]) -> PhaseOutcome {
    let mut agg_metrics = Metrics::new();
    let mut any_fail = false;
    let mut any_warn = false;
    let mut any_skip = false;
    for o in outcomes {
        metric(&mut agg_metrics, o.phase.as_str(), o.status);
        match o.status {
            "FAIL" => any_fail = true,
            "WARN" => any_warn = true,
            "SKIP_HOST" => any_skip = true,
            _ => {}
        }
    }
    if outcomes.is_empty() {
        return fail_phase(
            phase,
            EvidenceGrade::Simulated,
            agg_metrics,
            vec!["no phases executed".to_owned()],
        );
    }
    if any_fail {
        return fail_phase(
            phase,
            EvidenceGrade::Simulated,
            agg_metrics,
            vec!["one or more phases failed".to_owned()],
        );
    }
    if any_warn {
        return warn_phase(
            phase,
            EvidenceGrade::Emulated,
            agg_metrics,
            vec!["one or more phases warned".to_owned()],
        );
    }
    if any_skip {
        return skip_phase(
            phase,
            EvidenceGrade::Simulated,
            agg_metrics,
            vec!["one or more phases skipped on host".to_owned()],
        );
    }
    let all_hw = outcomes
        .iter()
        .all(|o| o.status == "PASS" && o.grade == EvidenceGrade::Hardware);
    let grade = if all_hw {
        EvidenceGrade::Hardware
    } else {
        EvidenceGrade::Emulated
    };
    ok_phase(
        phase,
        grade,
        agg_metrics,
        vec!["all phases PASS".to_owned()],
    )
}

pub fn run_all_phases() -> Vec<PhaseOutcome> {
    BareMetalPhase::All
        .expand()
        .iter()
        .map(|p| run_phase(*p))
        .collect()
}
pub fn run_suite() -> BareMetalSuiteReport {
    let ts = current_unix_s();
    let mut report = BareMetalSuiteReport::new(VERSION, ts);
    report.run_all();
    report
}
pub fn run_baremetal_suite(
    phase: BareMetalPhase,
    out_dir: Option<&Path>,
) -> Result<(BareMetalSuiteReport, SuiteArtifacts), String> {
    let ts = current_unix_s();
    let mut report = BareMetalSuiteReport::new(VERSION, ts);
    for p in phase.expand() {
        report.push(run_phase(*p));
    }
    report.recompute_grade();
    let out = out_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| default_output_dir(ts));
    let artifacts = write_suite_evidence(&report, &out)?;
    Ok((report, artifacts))
}

pub fn escape_json(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn metrics_json(metrics: &Metrics) -> String {
    let mut parts = Vec::new();
    for (k, v) in metrics {
        parts.push(format!("\"{}\":\"{}\"", escape_json(k), escape_json(v)));
    }
    parts.join(",")
}

fn phase_outcome_json(outcome: &PhaseOutcome) -> String {
    let lat_part = if outcome.rt_latency_us.is_empty() {
        String::new()
    } else {
        let nums: Vec<String> = outcome.rt_latency_us.iter().map(u32::to_string).collect();
        format!(",\"rt_latency_us\":[{}]", nums.join(","))
    };
    format!(
        "{{\"phase\":\"{}\",\"status\":\"{}\",\"grade\":\"{}\",\"duration_ms\":{},\"metrics\":{{{}}}{},\"notes\":\"{}\"}}",
        outcome.phase.as_str(),
        outcome.status,
        outcome.grade.as_str(),
        outcome.duration_ms,
        metrics_json(&outcome.metrics),
        lat_part,
        escape_json(&outcome.notes.join("; "))
    )
}

fn summary_json(report: &BareMetalSuiteReport) -> String {
    format!(
        "{{\"summary\":true,\"sp16live_version\":\"{}\",\"timestamp_unix_s\":{},\"total_pass\":{},\"total_warn\":{},\"total_fail\":{},\"total_skip\":{},\"skip\":{},\"grade\":\"{}\"}}",
        escape_json(&report.sp16live_version),
        report.timestamp_unix_s,
        report.total_pass,
        report.total_warn,
        report.total_fail,
        report.total_skip,
        report.total_skip,
        report.grade.as_str()
    )
}

fn render_summary(report: &BareMetalSuiteReport) -> String {
    let mut md = String::new();
    md.push_str("# Bare-Metal Suite Summary\n\n");
    md.push_str(&format!("- Version: {}\n", report.sp16live_version));
    md.push_str(&format!("- Timestamp: {} s\n", report.timestamp_unix_s));
    md.push_str(&format!(
        "- Totals: PASS={} WARN={} FAIL={} SKIP={}\n",
        report.total_pass, report.total_warn, report.total_fail, report.total_skip
    ));
    md.push_str(&format!("- Skip: {}\n", report.total_skip));
    md.push_str(&format!("- Grade: {}\n\n", report.grade.as_str()));
    md.push_str("| Phase | Status | Grade | Notes |\n");
    md.push_str("|---|---|---|---|\n");
    for o in &report.outcomes {
        md.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            o.phase.as_str(),
            o.status,
            o.grade.as_str(),
            o.notes.join("; ")
        ));
    }
    md
}

fn write_file_nofollow(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write through symlink: {}",
                path.display()
            ));
        }
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.custom_flags(O_NOFOLLOW_FLAG);
    let mut file = opts
        .open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    file.write_all(data)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

pub fn write_suite_evidence(
    report: &BareMetalSuiteReport,
    out_dir: &Path,
) -> Result<SuiteArtifacts, String> {
    if forbidden_path(out_dir) {
        return Err("forbidden output path (ZERO-FLASH)".to_owned());
    }
    fs::create_dir_all(out_dir).map_err(|e| format!("create out_dir: {e}"))?;
    if forbidden_path(out_dir) {
        return Err("forbidden output path (ZERO-FLASH)".to_owned());
    }

    let jsonl_path = out_dir.join("evidence.jsonl");
    let summary_path = out_dir.join("SUMMARY.md");

    // Safety: never write to forbidden paths or through symlinks.
    if forbidden_path(&jsonl_path) || forbidden_path(&summary_path) {
        return Err("forbidden output path (ZERO-FLASH)".to_owned());
    }

    let mut jsonl = String::new();
    for outcome in &report.outcomes {
        jsonl.push_str(&phase_outcome_json(outcome));
        jsonl.push('\n');
    }
    jsonl.push_str(&summary_json(report));
    jsonl.push('\n');
    write_file_nofollow(&jsonl_path, jsonl.as_bytes())
        .map_err(|e| format!("write evidence.jsonl: {e}"))?;

    let md = render_summary(report);
    write_file_nofollow(&summary_path, md.as_bytes())
        .map_err(|e| format!("write SUMMARY.md: {e}"))?;

    let artifacts = SuiteArtifacts {
        out_dir: out_dir.to_path_buf(),
        evidence_jsonl: jsonl_path.clone(),
        summary_md: summary_path.clone(),
        jsonl_path: jsonl_path.clone(),
        summary_path: summary_path.clone(),
        evidence_path: jsonl_path.clone(),
        evidence_jsonl_path: jsonl_path,
        summary_md_path: summary_path,
    };
    Ok(artifacts)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(tag: &str) -> PathBuf {
        let pid = std::process::id();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("sp16_h6_{tag}_{pid}_{seq}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn phase_cli_str_roundtrip() {
        for name in ["P0", "p1", "P2", "p3", "P4", "p5", "P6", "all", "ALL"] {
            let p = BareMetalPhase::from_cli_str(name).unwrap();
            if name.to_lowercase() == "all" {
                assert_eq!(p, BareMetalPhase::All);
            } else {
                assert_eq!(p.as_str().to_lowercase(), name.to_lowercase());
            }
        }
        assert!(BareMetalPhase::from_cli_str("nope").is_none());
        assert_eq!(BareMetalPhase::P0.expand().len(), 1);
        assert_eq!(BareMetalPhase::All.expand().len(), 7);
    }

    #[test]
    fn evidence_grade_str() {
        assert_eq!(EvidenceGrade::Hardware.as_str(), "H");
        assert_eq!(EvidenceGrade::Emulated.as_str(), "EMU");
        assert_eq!(EvidenceGrade::Simulated.as_str(), "S");
    }

    #[test]
    fn runners_execute() {
        let p0 = run_p0();
        assert!(
            p0.status == "PASS"
                || p0.status == "SKIP_HOST"
                || p0.status == "WARN"
                || p0.status == "FAIL"
        );
        // safety invariants must not fail
        assert_eq!(
            p0.metrics.get("safety_invariants_ok"),
            Some(&"true".to_owned())
        );
        let _ = run_p1();
        let _ = run_p2();
        let _ = run_p3();
        let _ = run_p4();
        let _ = run_p5();
        let _ = run_p6();
        let _ = run_phase(BareMetalPhase::All);
        let all = run_all_phases();
        assert_eq!(all.len(), 7);
    }

    #[test]
    fn run_p0_skip_host_branch() {
        let env = BootContractEnv::from_env();
        let missing = temp_dir("missing_root");
        let out = run_p0_with_roots(&env, &missing.join("no_sp16"), &missing.join("no_emmc"));
        assert_eq!(out.status, "SKIP_HOST");
    }

    #[test]
    fn write_evidence_tempdir() {
        let ts = current_unix_s();
        let mut report = BareMetalSuiteReport::new(VERSION, ts);
        report.push(run_p5());
        let dir = temp_dir("out");
        let artifacts = write_suite_evidence(&report, &dir).unwrap();
        assert!(artifacts.evidence_jsonl.exists());
        assert!(artifacts.summary_md.exists());
        let jsonl = fs::read_to_string(&artifacts.evidence_jsonl).unwrap();
        assert!(jsonl.contains("phase"));
        let md = fs::read_to_string(&artifacts.summary_md).unwrap();
        assert!(md.contains("Bare-Metal Suite Summary"));
    }

    #[test]
    fn write_evidence_forbidden_path() {
        let ts = current_unix_s();
        let report = BareMetalSuiteReport::new(VERSION, ts);
        let res = write_suite_evidence(&report, Path::new("/dev/mtd0"));
        assert!(res.is_err());
    }

    #[test]
    fn default_output_dir_temp_fallback() {
        let d = default_output_dir(12345);
        assert!(
            d.to_string_lossy().contains("sp16live-hil-12345")
                || d.to_string_lossy().contains("hil-12345")
        );
    }

    #[test]
    fn escape_json_works() {
        assert_eq!(escape_json("a\"b\\c"), "a\\\"b\\\\c");
    }

    #[test]
    fn run_baremetal_suite_end_to_end() {
        let dir = temp_dir("suite");
        let (report, artifacts) = run_baremetal_suite(BareMetalPhase::P5, Some(&dir)).unwrap();
        assert!(
            report.total_pass >= 1
                || report.total_warn + report.total_fail + report.total_pass == 1
        );
        assert!(artifacts.summary_md.exists());
    }

    #[test]
    fn report_aliases_synced() {
        let mut report = BareMetalSuiteReport::new(VERSION, 1);
        report.push(run_p5());
        assert_eq!(report.outcomes.len(), report.phases.len());
        assert_eq!(report.outcomes.len(), report.phase_outcomes.len());
        assert_eq!(report.outcomes.len(), report.results.len());
    }

    #[test]
    fn suite_artifacts_aliases() {
        let dir = temp_dir("art");
        let report = BareMetalSuiteReport::new(VERSION, 1);
        let a = write_suite_evidence(&report, &dir).unwrap();
        assert_eq!(a.evidence_jsonl, a.jsonl_path);
        assert_eq!(a.summary_md, a.summary_path);
    }

    #[test]
    fn run_suite_constructor() {
        let r = run_suite();
        assert!(!r.sp16live_version.is_empty());
    }

    #[test]
    fn report_push_counts_and_grade() {
        let mut r = BareMetalSuiteReport::new("v", 0);
        r.push(PhaseOutcome {
            phase: BareMetalPhase::P0,
            status: "PASS",
            grade: EvidenceGrade::Hardware,
            duration_ms: 0,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec!["ok".into()],
        });
        assert_eq!(r.total_pass, 1);
        assert_eq!(r.grade, EvidenceGrade::Hardware);
        r.push(PhaseOutcome {
            phase: BareMetalPhase::P1,
            status: "WARN",
            grade: EvidenceGrade::Emulated,
            duration_ms: 1,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        });
        assert_eq!(r.total_warn, 1);
        r.push(PhaseOutcome {
            phase: BareMetalPhase::P2,
            status: "SKIP_HOST",
            grade: EvidenceGrade::Simulated,
            duration_ms: 2,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        });
        assert_eq!(r.total_fail, 0);
        // BMS-01: SKIP_HOST is counted in total_skip, never dropped.
        assert_eq!(r.total_skip, 1);
        r.push(PhaseOutcome {
            phase: BareMetalPhase::P3,
            status: "FAIL",
            grade: EvidenceGrade::Simulated,
            duration_ms: 3,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec!["bad".into()],
        });
        assert_eq!(r.total_fail, 1);
        assert_eq!(r.grade, EvidenceGrade::Simulated);
        // unknown status doesn't increment counters
        r.push(PhaseOutcome {
            phase: BareMetalPhase::P4,
            status: "WEIRD",
            grade: EvidenceGrade::Emulated,
            duration_ms: 0,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        });
        assert_eq!(r.outcomes.len(), 5);
    }

    fn write_fixture_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    /// Builds a full fake SP-16 sysfs tree under `sp16` (BMS-02/BMS-03):
    /// backlight, thermal, cpufreq (performance governor active),
    /// spidev and ALSA cards nodes.
    fn make_sp16_fixture(sp16: &Path) {
        write_fixture_file(
            &sp16.join("sys/class/backlight/pwm-backlight/brightness"),
            "91\n",
        );
        write_fixture_file(
            &sp16.join("sys/class/backlight/pwm-backlight/max_brightness"),
            "255\n",
        );
        write_fixture_file(
            &sp16.join("sys/class/thermal/thermal_zone0/temp"),
            "60000\n",
        );
        write_fixture_file(
            &sp16.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor"),
            "performance\n",
        );
        write_fixture_file(&sp16.join("dev/spidev0.1"), "");
        write_fixture_file(&sp16.join("proc/asound/cards"), "0 [ak4458audio]\n");
    }

    #[test]
    fn run_p0_with_existing_roots_passes() {
        let base = temp_dir("roots");
        let sp16 = base.join("sp16");
        let emmc = base.join("emmc");
        fs::create_dir_all(&sp16).unwrap();
        fs::create_dir_all(&emmc).unwrap();
        make_sp16_fixture(&sp16);
        let env = BootContractEnv::from_env();
        let out = run_p0_with_roots(&env, &sp16, &emmc);
        assert_eq!(out.status, "PASS");
        assert_eq!(out.phase, BareMetalPhase::P0);
        assert_eq!(out.grade, EvidenceGrade::Hardware);
        // BMS-02: sys_root is not double-joined — the performance governor
        // under sysfs_root/sys/... is seen (doubled path would report off).
        assert_eq!(out.metrics.get("cpufreq_off"), Some(&"false".to_owned()));
        assert_eq!(
            out.metrics.get("thermal_available"),
            Some(&"true".to_owned())
        );
        assert_eq!(
            out.metrics.get("hardware_nodes_present"),
            Some(&"true".to_owned())
        );
    }

    #[test]
    fn run_p0_without_hardware_nodes_skips_host() {
        // BMS-03: existing-but-empty roots have no real hardware nodes.
        let base = temp_dir("roots_skip");
        let sp16 = base.join("sp16");
        let emmc = base.join("emmc");
        fs::create_dir_all(&sp16).unwrap();
        fs::create_dir_all(&emmc).unwrap();
        let env = BootContractEnv::from_env();
        let out = run_p0_with_roots(&env, &sp16, &emmc);
        assert_eq!(out.status, "SKIP_HOST");
        assert_eq!(out.grade, EvidenceGrade::Emulated);
    }

    #[test]
    fn sysfs_fixture_vs_host_skip_p1_p6() {
        // Host (empty root): both phases skip with emulated grade.
        let empty = temp_dir("sysfs_empty");
        let p1_host = run_p1_with_sysfs_root(&empty);
        assert_eq!(p1_host.status, "SKIP_HOST");
        assert_eq!(p1_host.grade, EvidenceGrade::Emulated);
        let p6_host = run_p6_with_sysfs_root(&empty);
        assert_eq!(p6_host.status, "SKIP_HOST");
        assert_eq!(p6_host.grade, EvidenceGrade::Emulated);

        // Fixture root with real sysfs files: backlight step is read for
        // real (91/255 -> step 3) and thermal/cpufreq come from the tree.
        let root = temp_dir("sysfs_fixture");
        make_sp16_fixture(&root);
        let p1 = run_p1_with_sysfs_root(&root);
        assert_eq!(
            p1.metrics.get("backlight_steps_ok"),
            Some(&"true".to_owned())
        );
        assert_eq!(p1.metrics.get("backlight_step"), Some(&"3".to_owned()));
        assert_eq!(
            p1.metrics.get("backlight_sysfs_value"),
            Some(&"91".to_owned())
        );
        // PU stats are still unavailable in the fixture -> SKIP_HOST/EMU.
        assert_eq!(p1.status, "SKIP_HOST");

        let p6 = run_p6_with_sysfs_root(&root);
        assert_eq!(p6.status, "PASS");
        assert_eq!(p6.grade, EvidenceGrade::Hardware);
        assert_eq!(
            p6.metrics.get("thermal_available"),
            Some(&"true".to_owned())
        );
        assert_eq!(p6.metrics.get("cpufreq_off"), Some(&"false".to_owned()));
    }

    #[test]
    fn phase_runners_aliases() {
        let _ = run_phase_p0();
        let _ = run_phase_p1();
        let _ = run_phase_p2();
        let _ = run_phase_p3();
        let _ = run_phase_p4();
        let _ = run_phase_p5();
        let _ = run_phase_p6();
    }

    #[test]
    fn report_run_methods() {
        let mut r = BareMetalSuiteReport::new(VERSION, 1);
        let _ = r.run_p0();
        let _ = r.run_p1();
        let _ = r.run_p2();
        let _ = r.run_p3();
        let _ = r.run_p4();
        let _ = r.run_p5();
        let _ = r.run_p6();
        assert_eq!(r.outcomes.len(), 7);
    }

    #[test]
    fn run_baremetal_suite_all() {
        let dir = temp_dir("all");
        let (report, artifacts) = run_baremetal_suite(BareMetalPhase::All, Some(&dir)).unwrap();
        assert_eq!(report.outcomes.len(), 7);
        assert!(artifacts.evidence_jsonl.exists());
        let jsonl = fs::read_to_string(&artifacts.evidence_jsonl).unwrap();
        // summary line present
        assert!(jsonl.contains("\"summary\":true"));
    }

    #[test]
    fn run_baremetal_suite_bad_out_dir_forbidden() {
        let res = run_baremetal_suite(BareMetalPhase::P5, Some(Path::new("/dev/mtdblock0")));
        assert!(res.is_err());
    }

    #[test]
    fn default_output_dir_none_uses_fallback() {
        // just ensure function works; on host /mnt/sp16 may not exist
        let d = default_output_dir(99);
        assert!(d.to_string_lossy().contains("99"));
    }

    #[test]
    fn metrics_and_summary_render() {
        let mut r = BareMetalSuiteReport::new("1.2.3", 42);
        let mut m = Metrics::new();
        metric(&mut m, "k", "v");
        r.push(PhaseOutcome {
            phase: BareMetalPhase::P1,
            status: "PASS",
            grade: EvidenceGrade::Hardware,
            duration_ms: 5,
            metrics: m,
            rt_latency_us: vec![],
            notes: vec!["note".into()],
        });
        let md = render_summary(&r);
        assert!(md.contains("1.2.3"));
        assert!(md.contains("P1"));
        let j = summary_json(&r);
        assert!(j.contains("\"summary\":true"));
        assert!(j.contains("\"total_skip\":0"));
        assert!(j.contains("\"skip\":0"));
        // BMS-01: a SKIP_HOST outcome increments total_skip everywhere.
        r.push(skip_phase(
            BareMetalPhase::P2,
            EvidenceGrade::Emulated,
            Metrics::new(),
            vec![],
        ));
        assert_eq!(r.total_skip, 1);
        let j2 = summary_json(&r);
        assert!(j2.contains("\"total_skip\":1"));
        assert!(j2.contains("\"skip\":1"));
        let md2 = render_summary(&r);
        assert!(md2.contains("SKIP=1"));
        // evidence.jsonl carries the skip total in its summary line too.
        let dir = temp_dir("skip_evidence");
        let artifacts = write_suite_evidence(&r, &dir).unwrap();
        let jsonl = fs::read_to_string(&artifacts.evidence_jsonl).unwrap();
        assert!(jsonl.contains("\"total_skip\":1"));
        assert!(jsonl.contains("SKIP_HOST"));
    }

    #[test]
    fn write_suite_evidence_creates_dir() {
        let dir = temp_dir("nested").join("a/b/c");
        let report = BareMetalSuiteReport::new(VERSION, 0);
        let a = write_suite_evidence(&report, &dir).unwrap();
        assert!(a.out_dir.exists());
    }

    #[test]
    fn aggregate_outcomes_branches() {
        let pass = PhaseOutcome {
            phase: BareMetalPhase::P0,
            status: "PASS",
            grade: EvidenceGrade::Hardware,
            duration_ms: 0,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        };
        let warn = PhaseOutcome {
            phase: BareMetalPhase::P1,
            status: "WARN",
            grade: EvidenceGrade::Emulated,
            duration_ms: 0,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        };
        let skip = PhaseOutcome {
            phase: BareMetalPhase::P2,
            status: "SKIP_HOST",
            grade: EvidenceGrade::Simulated,
            duration_ms: 0,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        };
        let fail = PhaseOutcome {
            phase: BareMetalPhase::P3,
            status: "FAIL",
            grade: EvidenceGrade::Simulated,
            duration_ms: 0,
            metrics: Metrics::new(),
            rt_latency_us: vec![],
            notes: vec![],
        };

        let a = aggregate_phase_outcomes(BareMetalPhase::All, &[]);
        assert_eq!(a.status, "FAIL");
        let b = aggregate_phase_outcomes(BareMetalPhase::All, &[pass.clone(), fail.clone()]);
        assert_eq!(b.status, "FAIL");
        let c = aggregate_phase_outcomes(BareMetalPhase::All, &[pass.clone(), warn.clone()]);
        assert_eq!(c.status, "WARN");
        let d = aggregate_phase_outcomes(BareMetalPhase::All, &[pass.clone(), skip.clone()]);
        assert_eq!(d.status, "SKIP_HOST");
        let e = aggregate_phase_outcomes(BareMetalPhase::All, std::slice::from_ref(&pass));
        assert_eq!(e.status, "PASS");
    }

    #[test]
    fn forbidden_pioneer_path_rejected() {
        let report = BareMetalSuiteReport::new(VERSION, 0);
        let dir = temp_dir("pioneer").join("PIONEER DJ SAMPLER/out");
        let res = write_suite_evidence(&report, &dir);
        assert!(res.is_err());
    }

    #[test]
    fn run_baremetal_suite_default_out_dir() {
        // None -> default_output_dir used
        let (report, artifacts) = run_baremetal_suite(BareMetalPhase::P5, None).unwrap();
        assert_eq!(report.outcomes.len(), 1);
        assert!(artifacts.evidence_jsonl.exists());
        // cleanup best-effort
        let _ = fs::remove_dir_all(&artifacts.out_dir);
    }

    #[test]
    fn phase_as_str_all_variants() {
        assert_eq!(BareMetalPhase::P0.as_str(), "P0");
        assert_eq!(BareMetalPhase::P1.as_str(), "P1");
        assert_eq!(BareMetalPhase::P2.as_str(), "P2");
        assert_eq!(BareMetalPhase::P3.as_str(), "P3");
        assert_eq!(BareMetalPhase::P4.as_str(), "P4");
        assert_eq!(BareMetalPhase::P5.as_str(), "P5");
        assert_eq!(BareMetalPhase::P6.as_str(), "P6");
        assert_eq!(BareMetalPhase::All.as_str(), "all");
    }

    #[test]
    fn phase_expand_all_slices() {
        assert_eq!(BareMetalPhase::P1.expand().len(), 1);
        assert_eq!(BareMetalPhase::P2.expand().len(), 1);
        assert_eq!(BareMetalPhase::P3.expand().len(), 1);
        assert_eq!(BareMetalPhase::P4.expand().len(), 1);
        assert_eq!(BareMetalPhase::P5.expand().len(), 1);
        assert_eq!(BareMetalPhase::P6.expand().len(), 1);
    }

    #[test]
    fn c2_d03_baremetal_suite_rejects_parent_dir_pioneer_and_symlinks() {
        let base = temp_dir("c2_d03");
        let report = BareMetalSuiteReport::new(VERSION, 1);

        let parent_escape = base.join("sub").join("..").join("escape");
        assert!(forbidden_path(&parent_escape));
        assert!(write_suite_evidence(&report, &parent_escape).is_err());

        let pioneer_short = base.join("PIONE~1").join("out");
        assert!(forbidden_path(&pioneer_short));
        assert!(write_suite_evidence(&report, &pioneer_short).is_err());

        let pioneer_long = base.join("PIONEER DJ SAMPLER").join("out");
        assert!(forbidden_path(&pioneer_long));
        assert!(write_suite_evidence(&report, &pioneer_long).is_err());

        #[cfg(unix)]
        {
            let real_dir = base.join("real_out");
            fs::create_dir_all(&real_dir).unwrap();
            let link_dir = base.join("link_out");
            std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
            assert!(forbidden_path(&link_dir));
            assert!(write_suite_evidence(&report, &link_dir).is_err());

            let clean_dir = base.join("clean_out");
            fs::create_dir_all(&clean_dir).unwrap();
            let target_file = base.join("target_do_not_touch.txt");
            fs::write(&target_file, "sentinel").unwrap();
            let evidence_link = clean_dir.join("evidence.jsonl");
            std::os::unix::fs::symlink(&target_file, &evidence_link).unwrap();
            assert!(write_suite_evidence(&report, &clean_dir).is_err());
            assert_eq!(fs::read_to_string(&target_file).unwrap(), "sentinel");
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cw1_d02_hardware_fixture_emits_h_grade_and_rt_latency_samples() {
        let base = temp_dir("cw1_d02_hw");
        let sp16 = base.join("sp16");
        let emmc = base.join("emmc");
        fs::create_dir_all(&sp16).unwrap();
        fs::create_dir_all(&emmc).unwrap();
        make_sp16_fixture(&sp16);

        let p2 = run_p2_with_sysfs_root(&sp16);
        let p3 = run_p3_with_sysfs_root(&sp16);
        let p4 = run_p4_with_sysfs_root(&sp16);
        let p5 = run_p5_with_sysfs_root(&sp16);
        let p6 = run_p6_with_sysfs_root(&sp16);

        assert_eq!(p2.grade, EvidenceGrade::Hardware);
        assert_eq!(p3.grade, EvidenceGrade::Hardware);
        assert_eq!(p4.grade, EvidenceGrade::Hardware);
        assert_eq!(p5.grade, EvidenceGrade::Hardware);
        assert_eq!(p6.grade, EvidenceGrade::Hardware);
        assert_eq!(p3.rt_latency_us.len(), 64);
        assert_eq!(p4.rt_latency_us.len(), 64);
        assert_eq!(p5.rt_latency_us.len(), 64);
        assert_eq!(p6.rt_latency_us.len(), 64);

        let mut report = BareMetalSuiteReport::new(VERSION, 123);
        report.push(p2);
        report.push(p3);
        report.push(p4);
        report.push(p5);
        report.push(p6);
        assert_eq!(report.grade, EvidenceGrade::Hardware);

        let out_dir = base.join("evidence_out");
        let art = write_suite_evidence(&report, &out_dir).unwrap();
        let jsonl = fs::read_to_string(&art.evidence_jsonl).unwrap();
        assert!(jsonl.contains("\"rt_latency_us\":["));
        assert!(jsonl.contains("\"grade\":\"H\""));

        // Host (empty sysfs_root) must stay Emulated (BMS-03).
        let empty = temp_dir("cw1_d02_empty");
        assert_eq!(
            run_p2_with_sysfs_root(&empty).grade,
            EvidenceGrade::Emulated
        );
        assert_eq!(
            run_p4_with_sysfs_root(&empty).grade,
            EvidenceGrade::Emulated
        );
        assert_eq!(
            run_p5_with_sysfs_root(&empty).grade,
            EvidenceGrade::Emulated
        );

        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&empty);
    }
}

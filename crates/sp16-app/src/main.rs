#![forbid(unsafe_code)]

use std::env;
use std::process::ExitCode;

use sp16_audio::run_dsp_neon_self_check;
use sp16_core::{
    BudgetPool, Dac7811Code, FocusContext, LampFrame, MemoryBudget, PadMode, RackId, RackLayer,
    RtFocusWord, TrackId, MIB,
};
use sp16_hal_sys::{
    clamp_dimmer, clamp_led_rgb, crc16_x25, dac7811_encode_be, is_forbidden_device_path,
};
use sp16_model::{AppModel, Command};
use sp16_render::{DamageTracker, HeadlessRenderer, RendererBackend};
use sp16_ui::view;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn verify_hardware_invariants() -> Result<(), &'static str> {
    let forbidden = [
        "/dev/mtd0",
        "/dev/ubi0",
        "/dev/mmcblk0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/watchdog",                             // safety-guard-literal
        "/sys/class/backlight/backlight/brightness", // safety-guard-literal
        "/dev/mem",
    ];
    for path in forbidden {
        if !is_forbidden_device_path(path) {
            return Err("hardware guard failed to block forbidden device path");
        }
    }

    let allowed = ["/dev/spidev0.1", "/dev/subucom_spi0.1"];
    for path in allowed {
        if is_forbidden_device_path(path) {
            return Err("hardware guard blocked canonical panel SPI path");
        }
    }

    if clamp_led_rgb(255) != 74 || clamp_led_rgb(-1) != 0 {
        return Err("LED RGB clamp invariant mismatch");
    }
    if clamp_dimmer(0) != 1 || clamp_dimmer(10) != 4 {
        return Err("panel dimmer clamp invariant mismatch");
    }

    let core_dac = Dac7811Code::clamped(1000).to_be_wire();
    let hal_dac = dac7811_encode_be(1000);
    if core_dac != hal_dac || hal_dac != [0x13, 0xE8] {
        return Err("DAC7811 big-endian wire encoding mismatch");
    }

    if crc16_x25(b"123456789") != 0x906E {
        return Err("CRC-16/X-25 check vector mismatch");
    }

    let mut frame = LampFrame::new();
    frame.pads_rgb[0] = [255, 255, 255];
    frame.dimmer = 0;
    frame.clamp_in_place();
    if frame.pads_rgb[0] != [74, 74, 74] || frame.dimmer != 1 {
        return Err("LampFrame clamp_in_place invariant mismatch");
    }

    Ok(())
}

fn verify_rt_focus_word() -> Result<(), &'static str> {
    let ctx = FocusContext {
        focused_rack: RackId::from_const(7),
        selected_track: TrackId::from_const(11),
        pad_mode: PadMode::Chromatic,
        rack_layer: RackLayer::Synth,
        pads_captured: true,
        ..FocusContext::default()
    };

    let word = RtFocusWord::default();
    let snap = word.publish_next_epoch(&ctx);
    let loaded = word.load();

    if loaded != snap
        || loaded.focused_rack.get() != 7
        || loaded.selected_track.get() != 11
        || loaded.pad_mode != PadMode::Chromatic
        || loaded.rack_layer != RackLayer::Synth
        || !loaded.pads_captured
        || loaded.epoch != 1
    {
        return Err("RtFocusWord atomic pack/unpack mismatch");
    }
    Ok(())
}

fn verify_memory_budget() -> Result<(), &'static str> {
    let budget = MemoryBudget::new();
    {
        let Ok(_guard) = budget.try_reserve(BudgetPool::SamplePool, 64 * MIB) else {
            return Err("MemoryBudget failed valid reserve");
        };
        if budget.total_used() != 64 * MIB {
            return Err("MemoryBudget accounting mismatch");
        }
        if budget.try_reserve(BudgetPool::Ui, 33 * MIB).is_ok() {
            return Err("MemoryBudget failed to reject over-ceiling UI reserve");
        }
    }
    if budget.total_used() != 0 {
        return Err("MemoryBudget RAII guard failed to release on drop");
    }
    Ok(())
}

fn verify_ui_render_pipeline() -> Result<(), &'static str> {
    let mut model = AppModel::new();
    model.dispatch(Command::TogglePlay);
    let plan = view(&model.snapshot());
    let mut tracker = DamageTracker::new();
    tracker.mark_full_screen();
    let mut renderer = HeadlessRenderer::new();
    if renderer.submit(&plan, tracker.rects()).is_err() {
        return Err("HeadlessRenderer rejected valid RenderPlan");
    }
    Ok(())
}

pub fn run_self_check() -> Result<(), &'static str> {
    verify_hardware_invariants()?;
    verify_rt_focus_word()?;
    verify_memory_budget()?;
    if !run_dsp_neon_self_check() {
        return Err("sp16-neon NaN-clamp / DSF / sequencer self-check failed");
    }
    verify_ui_render_pipeline()?;
    Ok(())
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--version" | "-V") => {
            println!("sp16live {VERSION}");
            ExitCode::SUCCESS
        }
        Some("--self-check") => match run_self_check() {
            Ok(()) => {
                println!("sp16live --self-check: PASS (5/5 invariants verified)");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16live --self-check: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        None | Some("--help" | "-h") => {
            println!("sp16live {VERSION} - SP16:LIVE v3 (Mainline Linux 6.12 LTS)");
            println!("Usage: sp16live [--version | --self-check | --help]");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("sp16live: unknown argument '{other}' (use --help)");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_check_succeeds() {
        assert_eq!(run_self_check(), Ok(()));
    }
}

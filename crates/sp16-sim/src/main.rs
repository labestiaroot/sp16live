#![forbid(unsafe_code)]

use std::env;
use std::process::ExitCode;

use sp16_audio::{run_dsp_neon_self_check, AudioIoSink, NullAudioSink, StreamRing};
use sp16_core::{PadMode, RackId, ScreenId, TrackId};
use sp16_model::{AppModel, Command, DEFAULT_BPM_X100};
use sp16_render::{DamageTracker, HeadlessRenderer, RendererBackend, MAX_DAMAGE_RECTS};
use sp16_ui::{view, RectI16};

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn run_headless_smoke() -> Result<(), &'static str> {
    let mut model = AppModel::new();
    let r2 = RackId::from_const(2);
    let t5 = TrackId::from_const(5);

    if model.begin_tx(1).is_err() {
        return Err("UndoLog begin_tx failed");
    }
    model.dispatch(Command::SelectRack(r2));
    model.dispatch(Command::SelectTrack(t5));
    model.dispatch(Command::SetPadMode(PadMode::Slice));
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    model.dispatch(Command::SetBpmX100(13_200));
    if model.commit_tx().is_err() {
        return Err("UndoLog commit_tx failed");
    }

    let snap_after_edit = model.snapshot();
    if snap_after_edit.bpm_x100 != 13_200 || snap_after_edit.active_screen != ScreenId::Mixer {
        return Err("AppModel snapshot did not reflect committed transaction");
    }

    model.dispatch(Command::Undo);
    let snap_after_undo = model.snapshot();
    if snap_after_undo.bpm_x100 != DEFAULT_BPM_X100
        || snap_after_undo.active_screen != ScreenId::Home
    {
        return Err("AppModel undo did not restore previous state");
    }

    model.dispatch(Command::Redo);
    let snap_after_redo = model.snapshot();
    if snap_after_redo.bpm_x100 != 13_200 || snap_after_redo.active_screen != ScreenId::Mixer {
        return Err("AppModel redo did not reapply transaction");
    }

    let plan = view(&snap_after_redo);
    for target in &plan.touch_targets {
        if !target.meets_touch_target() {
            return Err("UI touch target below 44x40 minimum");
        }
    }

    let mut tracker = DamageTracker::new();
    for i in 0..24i16 {
        tracker.mark_dirty(RectI16::new((i % 8) * 90, (i / 8) * 140, 48, 48));
    }
    if tracker.rects().len() > MAX_DAMAGE_RECTS {
        return Err("DamageTracker exceeded MAX_DAMAGE_RECTS");
    }

    let mut renderer = HeadlessRenderer::new();
    if renderer.submit(&plan, tracker.rects()).is_err() {
        return Err("HeadlessRenderer failed to submit plan");
    }

    let ring = StreamRing::new_power_of_two(8);
    if ring.push(&[0.25, -0.25, 0.5, -0.5]) != 4 {
        return Err("StreamRing push failed");
    }
    let mut audio_buf = [0.0f32; 4];
    if ring.read(&mut audio_buf) != 4 {
        return Err("StreamRing read failed");
    }
    if ring.ack(4) != 4 {
        return Err("StreamRing ack failed");
    }

    let mut sink = NullAudioSink::new(44_100, 2);
    if sink.write_interleaved_f32(&audio_buf).is_err() {
        return Err("NullAudioSink write failed");
    }

    if !run_dsp_neon_self_check() {
        return Err("sp16-dsp NEON/scalar self-check failed");
    }

    Ok(())
}

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--version" | "-V") => {
            println!("sp16-sim {VERSION}");
            ExitCode::SUCCESS
        }
        Some("--headless-smoke") => match run_headless_smoke() {
            Ok(()) => {
                println!("sp16-sim --headless-smoke: PASS (TEA + Damage + Undo + Ring)");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("sp16-sim --headless-smoke: FAIL ({err})");
                ExitCode::FAILURE
            }
        },
        None | Some("--help" | "-h") => {
            println!("sp16-sim {VERSION} - SP16:LIVE v3 Desktop & Headless Simulator");
            println!("Usage: sp16-sim [--version | --headless-smoke | --help]");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("sp16-sim: unknown argument '{other}' (use --help)");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_smoke_succeeds() {
        assert_eq!(run_headless_smoke(), Ok(()));
    }
}

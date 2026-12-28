use sp16_audio::{AudioEngine, RtCommand, StretchMode};
use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    ModDest, ModSlotKind, ModSource, ModSourcesInput, PlaybackMode, SidechainGraph, SidechainNode,
    SidechainTapPoint, TrackModMatrix, BLOCK_FRAMES,
};

#[test]
fn b1_05_pre_vs_post_fader_send_rms_when_gain_zero() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let data = vec![0.8f32; 4096];

    let mut eng_post = AudioEngine::new();
    let _ = eng_post.load_track_sample_mono(rack, track, &data);
    eng_post.apply_command(RtCommand::SetTrackGain {
        rack,
        track,
        gain: 0.0,
    });
    eng_post.apply_command(RtCommand::SetTrackSends {
        rack,
        track,
        send_a: 1.0,
        send_b: 0.0,
    });
    eng_post.apply_command(RtCommand::SetSendPrePost {
        send_a_post: true,
        send_b_post: true,
    });
    eng_post.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let mut post_rms = 0.0f32;
    let mut post_tel = 0.0f32;
    for _ in 0..8 {
        let out = eng_post.process_block();
        for i in 0..BLOCK_FRAMES {
            post_rms += out.main_l[i] * out.main_l[i] + out.main_r[i] * out.main_r[i];
        }
        post_tel = eng_post.last_telemetry().master_vu.rms_l + eng_post.last_telemetry().master_vu.rms_r;
    }

    let mut eng_pre = AudioEngine::new();
    let _ = eng_pre.load_track_sample_mono(rack, track, &data);
    eng_pre.apply_command(RtCommand::SetTrackGain {
        rack,
        track,
        gain: 0.0,
    });
    eng_pre.apply_command(RtCommand::SetTrackSends {
        rack,
        track,
        send_a: 1.0,
        send_b: 0.0,
    });
    eng_pre.apply_command(RtCommand::SetSendPrePost {
        send_a_post: false,
        send_b_post: true,
    });
    eng_pre.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let mut pre_rms = 0.0f32;
    let mut pre_tel = 0.0f32;
    for _ in 0..8 {
        let out = eng_pre.process_block();
        for i in 0..BLOCK_FRAMES {
            pre_rms += out.main_l[i] * out.main_l[i] + out.main_r[i] * out.main_r[i];
        }
        pre_tel = eng_pre.last_telemetry().master_vu.rms_l + eng_pre.last_telemetry().master_vu.rms_r;
    }

    eprintln!("PRE_RMS={} POST_RMS={} PRE_TEL={} POST_TEL={}", pre_rms, post_rms, pre_tel, post_tel);
    assert!(
        pre_rms > post_rms + 1e-6,
        "pre={} post={}",
        pre_rms,
        post_rms
    );
}

#[test]
fn b1_06_sidechain_tap_point_selectable() {
    let src = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
    };
    let dst = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(1),
    };
    let mut graph = SidechainGraph::new();
    let _ = graph.connect_tap(src, dst, SidechainTapPoint::PreFader);
    assert_eq!(graph.tap_for(src, dst), SidechainTapPoint::PreFader);
    let _ = graph.connect_tap(src, dst, SidechainTapPoint::PostInsert);
    assert_eq!(graph.tap_for(src, dst), SidechainTapPoint::PostInsert);
    let _ = graph.connect_tap(src, dst, SidechainTapPoint::PostFader);
    assert_eq!(graph.tap_for(src, dst), SidechainTapPoint::PostFader);
}

#[test]
fn b1_07_master_tempo_voice_playback() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let mut data = vec![0.0f32; 8192];
    for (i, s) in data.iter_mut().enumerate() {
        *s = ((i as f32) * 0.01).sin() * 0.5;
    }
    let mut eng = AudioEngine::new();
    let _ = eng.load_track_sample_mono(rack, track, &data);
    eng.apply_command(RtCommand::SetTrackPlaybackMode {
        rack,
        track,
        mode: PlaybackMode::Loop,
    });
    eng.apply_command(RtCommand::SetTrackStretch {
        rack,
        track,
        mode: StretchMode::MasterTempo,
        ratio: 1.25,
    });
    eng.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let mut peak = 0.0f32;
    for _ in 0..16 {
        let out = eng.process_block();
        for i in 0..BLOCK_FRAMES {
            peak = peak.max(out.main_l[i].abs().max(out.main_r[i].abs()));
        }
    }
    assert!(peak > 0.01, "peak={}", peak);
}

#[test]
fn b1_11_mod_matrix_pitchbend_motion_ribbon_override() {
    let mut m = TrackModMatrix::new();
    assert!(m.set_slot(0, ModSource::PitchBend, ModDest::Pitch, 1.0, true));
    let out = m.evaluate(&ModSourcesInput {
        pitch_bend: 0.5,
        ..ModSourcesInput::ZERO
    });
    assert!((out.pitch - 0.5).abs() < 1e-6);

    let mut m2 = TrackModMatrix::new();
    assert!(m2.set_slot(0, ModSource::Motion, ModDest::Cutoff, 0.25, true));
    assert!(m2.set_slot(1, ModSource::Ribbon, ModDest::Level, -0.5, true));
    let out2 = m2.evaluate(&ModSourcesInput {
        motion: 1.0,
        ribbon: 1.0,
        ..ModSourcesInput::ZERO
    });
    assert!((out2.cutoff - 0.25).abs() < 1e-6);
    assert!((out2.level + 0.5).abs() < 1e-6);

    let mut m3 = TrackModMatrix::new();
    assert!(m3.set_slot(0, ModSource::Lfo1, ModDest::Pan, 0.5, true));
    assert!(m3.set_slot_with_kind(
        1,
        ModSource::Ribbon,
        ModDest::Pan,
        1.0,
        true,
        ModSlotKind::Override
    ));
    let out3 = m3.evaluate(&ModSourcesInput {
        lfo1: 1.0,
        ribbon: -1.0,
        ..ModSourcesInput::ZERO
    });
    assert!(out3.pan <= 0.0);
}

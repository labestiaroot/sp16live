use sp16_audio::{AudioEngine, RtCommand, SampleBuffer};
use sp16_core::{RackId, TrackId};
use sp16_dsp::{SidechainGraph, SidechainNode, SidechainTapPoint};

fn sum_rms(eng: &AudioEngine) -> f32 {
    let vu = eng.last_telemetry().master_vu;
    vu.rms_l + vu.rms_r
}

#[test]
fn send_pre_post_fader_tap_changes_rms_when_gain_zero() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);

    let mut post = AudioEngine::new();
    post.samples
        .insert(0, SampleBuffer::from_mono(vec![0.8; 4096].as_slice()));
    post.apply_command(RtCommand::SetTrackSampleSlot {
        rack,
        track,
        sample_slot: Some(0),
    });
    post.apply_command(RtCommand::SetTrackGain {
        rack,
        track,
        gain: 1.0,
    });
    post.apply_command(RtCommand::SetTrackSends {
        rack,
        track,
        send_a: 1.0,
        send_b: 0.0,
    });
    post.apply_command(RtCommand::SetSendPrePost {
        send_a_post: true,
        send_b_post: true,
    });
    post.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    for bi in 0..12 {
        let o = post.process_block();
        if bi < 3 { eprintln!("POST block={} main0={}", bi, o.main_l[0]); }
    }
    let post_rms = sum_rms(&post);

    let mut pre = AudioEngine::new();
    pre.samples
        .insert(0, SampleBuffer::from_mono(vec![0.8; 4096].as_slice()));
    pre.apply_command(RtCommand::SetTrackSampleSlot {
        rack,
        track,
        sample_slot: Some(0),
    });
    pre.apply_command(RtCommand::SetTrackGain {
        rack,
        track,
        gain: 1.0,
    });
    pre.apply_command(RtCommand::SetTrackSends {
        rack,
        track,
        send_a: 1.0,
        send_b: 0.0,
    });
    pre.apply_command(RtCommand::SetSendPrePost {
        send_a_post: false,
        send_b_post: true,
    });
    pre.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    for bi in 0..8 {
        let o = pre.process_block();
        eprintln!("PRE block={} main0={}", bi, o.main_l[0]);
    }
    let pre_rms = sum_rms(&pre);

    assert!(
        pre_rms > post_rms + 0.001,
        "pre-fader should be louder than post-fader when gain=0: pre={pre_rms} post={post_rms}"
    );
}

#[test]
fn sidechain_tap_point_api_selects_prefader_postinsert_postfader() {
    let mut g = SidechainGraph::new();
    let src = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
    };
    let dst = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(1),
    };
    let _ = g.connect_tap(src, dst, SidechainTapPoint::PreFader);
    assert_eq!(g.tap_for(src, dst), SidechainTapPoint::PreFader);
    let _ = g.connect_tap(src, dst, SidechainTapPoint::PostInsert);
    assert_eq!(g.tap_for(src, dst), SidechainTapPoint::PostInsert);
    let _ = g.connect_tap(src, dst, SidechainTapPoint::PostFader);
    assert_eq!(g.tap_for(src, dst), SidechainTapPoint::PostFader);
}

#[test]
fn master_tempo_stretch_mode_plays_back() {
    let mut eng = AudioEngine::new();
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let mut data = vec![0.0f32; 2048];
    for (i, s) in data.iter_mut().enumerate() {
        *s = ((i as f32) * 0.01).sin() * 0.5;
    }
    eng.samples
        .insert(0, SampleBuffer::from_mono(data.as_slice()));
    eng.apply_command(RtCommand::SetTrackSampleSlot {
        rack,
        track,
        sample_slot: Some(0),
    });
    eng.apply_command(RtCommand::SetTrackStretch {
        rack,
        track,
        mode: sp16_audio::StretchMode::MasterTempo,
        ratio: 1.0,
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
        eng.process_block();
        peak = peak.max(eng.last_telemetry().master_vu.peak_l);
    }
    assert!(
        peak > 0.01,
        "master tempo playback should produce audio, peak={peak}"
    );
}

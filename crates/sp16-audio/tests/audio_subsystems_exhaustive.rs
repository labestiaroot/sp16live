//! Exhaustive PR #15 coverage for `voice`, `sample_io`, `fx_pool`, and `clap`.

use std::f32::consts::TAU;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use sp16_audio::{
    build_test_clap_elf, decode_audio_bytes, decode_audio_file, decode_wav_bytes,
    encode_wav_stereo_bytes, pack_voice_tag, unpack_voice_tag, validate_armhf_clap_elf,
    ActiveTrackFxPool, BusFxSlot, ClapFaultMode, ClapFaultyPlugin, ClapGainFx, ClapHostPool,
    ClapPreflightError, ClapQuarantineLedger, ClapSlotBinding, ClapSlotRuntime, ClapSynthOsc,
    DelayBufferPool, DiskStreamSource, DiskStreamer, FxPoolError, FxSlotKind, GlobalVoicePool,
    SampleBank, SampleBuffer, SampleFormat, SampleIoError, SliceRegion, StealTier, StretchMode,
    VoiceRegionTriggerParams, VoiceTriggerParams, WavBitDepth, WavFileWriter,
    CLAP_CONSECUTIVE_OVERRUN_LIMIT, DELAY_4S_POOL_CAPACITY, EF_ARM_ABI_FLOAT_HARD,
    EF_ARM_ABI_FLOAT_SOFT, EF_ARM_EABI_VER5, ELF_CLASS_32, EM_ARM, ET_DYN, GLOBAL_VOICE_COUNT,
    MAX_CLAP_SLOTS, MAX_SAMPLE_SLOTS, TRACK_FX_POOL_CAPACITY,
};
use sp16_core::{FxSlotId, FxSlotTarget, MemoryBudget, RackId, SendBusId, TrackId};
use sp16_dsp::{
    AhdsrParams, FxParams, PlaybackMode, SamplerQuality, StockFxKind, StudioFxKind, SvfMode,
    BLOCK_FRAMES, SAMPLE_RATE_F32, SAMPLE_RATE_HZ,
};

trait TestUnwrap<T> {
    fn test(self, ctx: &str) -> Result<T, String>;
}

impl<T> TestUnwrap<T> for Option<T> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Some(v) => Ok(v),
            None => Err(format!("expected Some: {ctx}")),
        }
    }
}

impl<T, E: std::fmt::Debug> TestUnwrap<T> for Result<T, E> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(format!("expected Ok: {ctx}: {e:?}")),
        }
    }
}

fn must_err<T, E>(value: Result<T, E>, ctx: &str) -> Result<E, String> {
    match value {
        Ok(_) => Err(format!("expected Err: {ctx}")),
        Err(e) => Ok(e),
    }
}

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & 0x7F80_0000;
    if exp == 0x7F80_0000 {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn peak_abs(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |m, &v| m.max(v.abs()))
}

fn make_sine(len: usize, freq_hz: f32, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| amp * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin())
        .collect()
}

fn voice_params(
    rack: RackId,
    track: TrackId,
    sample_len: usize,
    playback_mode: PlaybackMode,
    velocity: f32,
    choke_group: u8,
) -> VoiceTriggerParams {
    VoiceTriggerParams {
        rack,
        track,
        sample_slot: 0,
        sample_len,
        playback_mode,
        velocity,
        pitch_semitones: 0.0,
        fine_cents: 0.0,
        choke_group,
        env_params: AhdsrParams::new(0, 0, 0, 1.0, 441_000),
        filter_mode: SvfMode::LowPass,
        filter_cutoff_hz: 20_000.0,
        filter_resonance: 0.0,
        sample_offset: 0,
    }
}

fn region_params(
    base: VoiceTriggerParams,
    region: SliceRegion,
    stretch_mode: StretchMode,
    ratio: f32,
) -> VoiceRegionTriggerParams {
    VoiceRegionTriggerParams {
        base,
        region,
        quality: SamplerQuality::Hermite4,
        stretch_mode,
        time_stretch_ratio: ratio,
        midi_note: 60,
    }
}

fn render_track(
    pool: &mut GlobalVoicePool,
    rack: RackId,
    track: TrackId,
    bank: &SampleBank,
) -> ([f32; BLOCK_FRAMES], [f32; BLOCK_FRAMES], usize) {
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    let mixed = pool.render_track_voices(rack, track, bank, (&mut l, &mut r), (1.0, 1.0));
    for &s in l.iter().chain(r.iter()) {
        assert!(is_strictly_clean(s), "dirty sample {:#010x}", s.to_bits());
    }
    (l, r, mixed)
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    cond()
}

fn mono_wav_bytes(samples: &[f32], sample_rate: u32, depth: WavBitDepth) -> Vec<u8> {
    let (fmt_tag, bits, bps): (u16, u16, usize) = match depth {
        WavBitDepth::Pcm16 => (1, 16, 2),
        WavBitDepth::Pcm24 => (1, 24, 3),
        WavBitDepth::Float32 => (3, 32, 4),
    };
    let channels: u16 = 1;
    let block_align = bps as u16;
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let data_bytes = (samples.len() * bps) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * bps);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&fmt_tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let s = s.clamp(-1.0, 1.0);
        match depth {
            WavBitDepth::Pcm16 => {
                let q = (s * 32_767.0).round() as i16;
                out.extend_from_slice(&q.to_le_bytes());
            }
            WavBitDepth::Pcm24 => {
                let q = (f64::from(s) * 8_388_607.0).round() as i32;
                let b = q.to_le_bytes();
                out.extend_from_slice(&b[0..3]);
            }
            WavBitDepth::Float32 => out.extend_from_slice(&s.to_le_bytes()),
        }
    }
    out
}

// ============================================================================
// 1. voice.rs
// ============================================================================

#[test]
fn voice_pack_unpack_tag_roundtrip_and_sentinel() -> Result<(), String> {
    for &(voice, seq) in &[(0usize, 0u64), (1, 1), (17, 12_345), (63, 0x03FF_FFFE)] {
        let tag = pack_voice_tag(voice, seq);
        assert_ne!(tag, u32::MAX);
        assert_eq!(unpack_voice_tag(tag), Some((voice, seq as u32)));
    }
    // Collision with sentinel is remapped and never returns u32::MAX.
    let edge = pack_voice_tag(63, 0x03FF_FFFF);
    assert_ne!(edge, u32::MAX);
    let unpacked = unpack_voice_tag(edge).test("remapped tag must unpack")?;
    assert_eq!(unpacked.0, 63);
    assert_eq!(unpack_voice_tag(u32::MAX), None);
    Ok(())
}

#[test]
fn voice_all_stretch_modes_render_clean_and_panic_releases_stretchers() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let mut bank = SampleBank::new();
    let src = make_sine(4096, 330.0, 0.6);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src).with_overview_peaks(64)));

    let mut pool = GlobalVoicePool::new();
    let t_off = TrackId::from_const(0);
    let t_wsola = TrackId::from_const(1);
    let t_pvoc = TrackId::from_const(2);

    let off = pool.trigger_voice_region(
        region_params(
            voice_params(r0, t_off, src.len(), PlaybackMode::Loop, 0.9, 0),
            SliceRegion::FULL,
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    assert_eq!(off.tier, StealTier::Idle);
    let (l, r, mixed) = render_track(&mut pool, r0, t_off, &bank);
    assert_eq!(mixed, 1);
    assert!(peak_abs(&l) > 0.01 && peak_abs(&r) > 0.01);

    let wsola = pool.trigger_voice_region(
        region_params(
            voice_params(r0, t_wsola, src.len(), PlaybackMode::Loop, 0.9, 0),
            SliceRegion::FULL,
            StretchMode::Wsola,
            1.25,
        ),
        |_, _| false,
    );
    let pvoc = pool.trigger_voice_region(
        region_params(
            voice_params(r0, t_pvoc, src.len(), PlaybackMode::Loop, 0.8, 0),
            SliceRegion::FULL,
            StretchMode::Pvoc,
            0.8,
        ),
        |_, _| false,
    );
    assert_eq!(wsola.tier, StealTier::Idle);
    assert_eq!(pvoc.tier, StealTier::Idle);
    assert_eq!(pool.active_stretch_slot_count(), 2);
    assert_eq!(
        pool.voice(wsola.voice_index).map(|v| v.stretch_mode),
        Some(StretchMode::Wsola)
    );
    assert_eq!(
        pool.voice(pvoc.voice_index).map(|v| v.stretch_mode),
        Some(StretchMode::Pvoc)
    );

    for track in [t_wsola, t_pvoc] {
        let mut saw_audio = false;
        for _ in 0..3 {
            let (bl, br, mixed) = render_track(&mut pool, r0, track, &bank);
            assert!(mixed >= 1);
            if peak_abs(&bl) > 0.0 || peak_abs(&br) > 0.0 {
                saw_audio = true;
            }
        }
        assert!(saw_audio, "stretched voice produced silence");
    }

    pool.panic_fade_all();
    assert_eq!(pool.active_stretch_slot_count(), 2);
    for track in [t_wsola, t_pvoc] {
        let (_bl, _br, mixed) = render_track(&mut pool, r0, track, &bank);
        assert!(mixed >= 1);
    }
    assert_eq!(pool.active_stretch_slot_count(), 0);
    Ok(())
}

#[test]
fn voice_reverse_playback_loop_and_slice_regions() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let mut bank = SampleBank::new();
    let src = make_sine(4096, 440.0, 0.55);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    // Region clamping invariants.
    assert_eq!(SliceRegion::FULL.clamp_to_len(4096), Some((0, 4096, 0)));
    assert_eq!(SliceRegion::new(0, 0, 0).clamp_to_len(4096), None);
    assert_eq!(SliceRegion::new(0, 10, 0).clamp_to_len(0), None);
    assert_eq!(
        SliceRegion::new(3000, 9999, 5000).clamp_to_len(4096),
        Some((3000, 4096, 4095))
    );

    // Reverse one-shot plays through and deactivates.
    let mut pool = GlobalVoicePool::new();
    let t_rev = TrackId::from_const(0);
    let rev = pool.trigger_voice_region(
        VoiceRegionTriggerParams::from(voice_params(
            r0,
            t_rev,
            src.len(),
            PlaybackMode::Reverse,
            0.9,
            0,
        )),
        |_, _| false,
    );
    assert_eq!(rev.tier, StealTier::Idle);
    let (l, _, mixed) = render_track(&mut pool, r0, t_rev, &bank);
    assert_eq!(mixed, 1);
    assert!(peak_abs(&l) > 0.01);
    for _ in 0..70 {
        let _ = render_track(&mut pool, r0, t_rev, &bank);
        if pool.voice(rev.voice_index).is_some_and(|v| !v.active) {
            break;
        }
    }
    assert!(pool.voice(rev.voice_index).is_some_and(|v| !v.active));

    // Reverse loop keeps looping.
    let t_rev_loop = TrackId::from_const(1);
    let rev_loop = pool.trigger_voice_region(
        VoiceRegionTriggerParams::from(voice_params(
            r0,
            t_rev_loop,
            src.len(),
            PlaybackMode::ReverseLoop,
            0.9,
            0,
        )),
        |_, _| false,
    );
    assert_eq!(rev_loop.tier, StealTier::Idle);
    for _ in 0..4 {
        let (bl, _, mixed) = render_track(&mut pool, r0, t_rev_loop, &bank);
        assert!(mixed >= 1);
        assert!(peak_abs(&bl) > 0.005);
    }
    assert!(pool.voice(rev_loop.voice_index).is_some_and(|v| v.active));

    // Loop region with independent loop_start.
    let t_loop = TrackId::from_const(2);
    let loop_alloc = pool.trigger_voice_region(
        region_params(
            voice_params(r0, t_loop, src.len(), PlaybackMode::Loop, 0.9, 0),
            SliceRegion::new(512, 2048, 1024),
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    assert_eq!(loop_alloc.tier, StealTier::Idle);
    {
        let v = pool.voice(loop_alloc.voice_index).test("voice slot")?;
        assert_eq!(v.sampler.start_frame(), 512);
        assert_eq!(v.sampler.end_frame(), 2048);
        assert_eq!(v.sampler.loop_start(), 1024);
    }
    for _ in 0..12 {
        let (bl, _, mixed) = render_track(&mut pool, r0, t_loop, &bank);
        assert!(mixed >= 1);
        assert!(peak_abs(&bl) > 0.005);
    }
    assert!(pool.voice(loop_alloc.voice_index).is_some_and(|v| v.active));

    // Slice region on a fresh pool for PingPong seam.
    let mut slice_pool = GlobalVoicePool::new();
    let slice_alloc = slice_pool.trigger_voice_region(
        region_params(
            voice_params(r0, t_rev, src.len(), PlaybackMode::PingPong, 0.9, 0),
            SliceRegion::new(2048, 2560, 2100),
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    {
        let v = slice_pool
            .voice(slice_alloc.voice_index)
            .test("slice voice")?;
        assert_eq!(v.sampler.start_frame(), 2048);
        assert_eq!(v.sampler.end_frame(), 2560);
        assert_eq!(v.sampler.loop_start(), 2100);
    }
    for _ in 0..6 {
        let (bl, _, mixed) = render_track(&mut slice_pool, r0, t_rev, &bank);
        assert!(mixed >= 1);
        assert!(peak_abs(&bl) > 0.005);
    }
    Ok(())
}

#[test]
fn voice_pitch_semitones_cents_choke_groups_and_subblock_delay() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let mut bank = SampleBank::new();
    let src = make_sine(4096, 220.0, 0.6);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    let mut pool = GlobalVoicePool::new();
    let t_base = TrackId::from_const(0);
    let t_oct = TrackId::from_const(1);
    let t_cents = TrackId::from_const(2);

    let mut p_base = voice_params(r0, t_base, src.len(), PlaybackMode::Loop, 0.9, 0);
    let mut p_oct = voice_params(r0, t_oct, src.len(), PlaybackMode::Loop, 0.9, 0);
    p_oct.pitch_semitones = 12.0;
    let mut p_cents = voice_params(r0, t_cents, src.len(), PlaybackMode::Loop, 0.9, 0);
    p_cents.fine_cents = 100.0;
    p_base.sample_offset = 7;

    assert_eq!(
        pool.trigger_voice(p_base, |_, _| false).tier,
        StealTier::Idle
    );
    assert_eq!(
        pool.trigger_voice(p_oct, |_, _| false).tier,
        StealTier::Idle
    );
    assert_eq!(
        pool.trigger_voice(p_cents, |_, _| false).tier,
        StealTier::Idle
    );

    let (base_l, _, _) = render_track(&mut pool, r0, t_base, &bank);
    let (oct_l, _, _) = render_track(&mut pool, r0, t_oct, &bank);
    let (cents_l, _, _) = render_track(&mut pool, r0, t_cents, &bank);

    // Sub-block start delay leaves the first 7 samples silent.
    assert!(base_l[..7].iter().all(|&s| s == 0.0));
    assert!(peak_abs(&base_l) > 0.01);
    assert!(peak_abs(&oct_l) > 0.01);
    assert!(peak_abs(&cents_l) > 0.01);
    assert!(base_l
        .iter()
        .zip(oct_l.iter())
        .any(|(a, b)| (a - b).abs() > 1e-4));
    assert!(base_l
        .iter()
        .zip(cents_l.iter())
        .any(|(a, b)| (a - b).abs() > 1e-4));

    pool.update_track_pitch(r0, t_oct, -12.0, 50.0);
    let (shifted_l, _, mixed) = render_track(&mut pool, r0, t_oct, &bank);
    assert!(mixed >= 1);
    assert!(peak_abs(&shifted_l) > 0.01);

    // Choke group isolation per rack and choke group 0 non-choking.
    let mut choke_pool = GlobalVoicePool::new();
    let t_a = TrackId::from_const(3);
    let t_b = TrackId::from_const(4);
    let a0 = choke_pool.trigger_voice(
        voice_params(r0, t_a, src.len(), PlaybackMode::Loop, 0.9, 1),
        |_, _| false,
    );
    let a1 = choke_pool.trigger_voice(
        voice_params(r0, t_b, src.len(), PlaybackMode::Loop, 0.9, 1),
        |_, _| false,
    );
    assert_eq!(a0.choked_count, 0);
    assert_eq!(a1.choked_count, 1);
    assert!(choke_pool
        .voice(a0.voice_index)
        .is_some_and(|v| v.is_releasing() && v.fade_out_16_rem == 16));
    let other_rack = choke_pool.trigger_voice(
        voice_params(r1, t_a, src.len(), PlaybackMode::Loop, 0.9, 1),
        |_, _| false,
    );
    assert_eq!(other_rack.choked_count, 0);
    let z0 = choke_pool.trigger_voice(
        voice_params(r0, t_a, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    let z1 = choke_pool.trigger_voice(
        voice_params(r0, t_a, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    assert_eq!(z0.choked_count, 0);
    assert_eq!(z1.choked_count, 0);
    Ok(())
}

#[test]
fn voice_stealing_over_64_tiers_dying_tail_and_governor_shedding() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let mut bank = SampleBank::new();
    let src = make_sine(4096, 440.0, 0.6);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    // 70 simultaneous triggers: first 64 idle, remaining steal oldest active.
    let mut pool = GlobalVoicePool::new();
    for i in 0..GLOBAL_VOICE_COUNT {
        let vel = if i == 3 { 0.2 } else { 0.9 };
        let alloc = pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, vel, 0),
            |_, _| false,
        );
        assert_eq!(alloc.tier, StealTier::Idle);
        assert_eq!(alloc.voice_index, i);
        assert_eq!(alloc.choked_count, 0);
    }
    assert_eq!(pool.active_voice_count(), GLOBAL_VOICE_COUNT);
    assert_eq!(pool.steal_count(), 0);
    assert_eq!(pool.active_dying_tail_count(), 0);

    for _ in 0..6 {
        let alloc = pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
            |_, _| false,
        );
        assert_eq!(alloc.tier, StealTier::ActiveLowestOldest);
        assert!(alloc.voice_index < GLOBAL_VOICE_COUNT);
    }
    assert_eq!(pool.steal_count(), 6);
    assert_eq!(pool.last_steal_tier(), Some(StealTier::ActiveLowestOldest));
    assert_eq!(pool.active_voice_count(), GLOBAL_VOICE_COUNT);
    assert!(pool.active_dying_tail_count() >= 1);

    // Dying tails fade out within one 64-frame block.
    let _ = render_track(&mut pool, r0, t0, &bank);
    assert_eq!(pool.active_dying_tail_count(), 0);

    // Tier 2: ReleasingLowest.
    let rel_idx = 5usize;
    if let Some(v) = pool.voice_mut(rel_idx) {
        v.env.release();
    }
    let s2 = pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    assert_eq!(s2.tier, StealTier::ReleasingLowest);
    assert_eq!(s2.voice_index, rel_idx);
    assert_eq!(pool.steal_count(), 7);

    // Tier 3: MutedOldest.
    let s3 = pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| true,
    );
    assert_eq!(s3.tier, StealTier::MutedOldest);
    assert_eq!(pool.steal_count(), 8);

    // Tier 4: ActiveLowestOldest.
    let s4 = pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    assert_eq!(s4.tier, StealTier::ActiveLowestOldest);
    assert_eq!(pool.steal_count(), 9);

    // Governor shedding: lowest-amplitude active voice receives a 16-sample fade.
    let mut shed_pool = GlobalVoicePool::new();
    let mut params_hi = voice_params(r0, t0, src.len(), PlaybackMode::Loop, 1.0, 0);
    params_hi.velocity = 1.0;
    assert_eq!(
        shed_pool.trigger_voice(params_hi, |_, _| false).tier,
        StealTier::Idle
    );
    let mut params_lo = voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.3, 0);
    params_lo.velocity = 0.3;
    let low = shed_pool.trigger_voice(params_lo, |_, _| false);
    assert_eq!(low.tier, StealTier::Idle);
    let mut params_mid = voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.7, 0);
    params_mid.velocity = 0.7;
    assert_eq!(
        shed_pool.trigger_voice(params_mid, |_, _| false).tier,
        StealTier::Idle
    );

    let expected = shed_pool
        .voices()
        .iter()
        .enumerate()
        .filter(|(_, v)| v.active && !v.is_idle())
        .min_by(|(ia, a), (ib, b)| {
            a.current_amplitude()
                .total_cmp(&b.current_amplitude())
                .then_with(|| ia.cmp(ib))
        })
        .map(|(i, _)| i)
        .test("active voices")?;
    assert!(shed_pool.shed_lowest_priority_voice());
    assert_eq!(expected, low.voice_index);
    assert!(shed_pool
        .voice(expected)
        .is_some_and(|v| v.fade_out_16_rem == 16 || v.is_releasing()));

    let mut shed_count = 0usize;
    loop {
        let _ = render_track(&mut shed_pool, r0, t0, &bank);
        if !shed_pool.shed_lowest_priority_voice() {
            break;
        }
        shed_count += 1;
        assert!(shed_count < 8, "shedding failed to converge");
    }
    let _ = render_track(&mut shed_pool, r0, t0, &bank);
    assert_eq!(shed_pool.active_voice_count(), 0);
    assert!(!shed_pool.shed_lowest_priority_voice());
    Ok(())
}

#[test]
fn voice_sample_bank_load_evict_bytes_and_overview_bins() -> Result<(), String> {
    let mut bank = SampleBank::new();
    assert_eq!(bank.total_resident_bytes(), 0);
    assert!(bank.get(0).is_none());

    let sine = make_sine(1024, 440.0, 0.8);
    let with_peaks = SampleBuffer::from_mono(&sine).with_overview_peaks(64);
    assert!(!with_peaks.overview_peaks().is_empty());
    assert!(with_peaks.overview_peaks().len() <= 64);
    assert!(with_peaks.overview_peaks().iter().any(|p| p.max > 0.4));
    assert!(with_peaks.overview_peaks().iter().any(|p| p.min < -0.4));
    assert_eq!(with_peaks.resident_bytes(), sine.len() * 2 * 4);
    assert_eq!(with_peaks.head_len(), sine.len());
    assert_eq!(with_peaks.len(), sine.len());

    assert!(bank.insert(0, with_peaks));
    assert_eq!(bank.total_resident_bytes(), sine.len() * 2 * 4);

    let st_l = vec![0.25f32; 512];
    let st_r = vec![-0.25f32; 512];
    let stereo = SampleBuffer::from_stereo(&st_l, &st_r);
    assert!(bank.insert(MAX_SAMPLE_SLOTS as u16 - 1, stereo));
    assert!(!bank.insert(MAX_SAMPLE_SLOTS as u16, SampleBuffer::from_mono(&sine)));
    assert_eq!(
        bank.total_resident_bytes(),
        sine.len() * 2 * 4 + 512 * 2 * 4
    );
    let last_slot = u16::try_from(MAX_SAMPLE_SLOTS - 1).test("slot fits u16")?;
    assert!(bank.get(last_slot).is_some());

    // Replace returns the displaced buffer without inline loss.
    let replacement = SampleBuffer::from_mono(&vec![0.1f32; 128]);
    let replaced = bank.replace(0, replacement);
    assert!(replaced.is_ok());
    if let Ok(Some(old)) = replaced {
        assert_eq!(old.head_len(), sine.len());
    } else {
        return Err("unexpected replace result".to_owned());
    }
    assert!(bank
        .replace(MAX_SAMPLE_SLOTS as u16, SampleBuffer::from_mono(&sine))
        .is_err());

    // Take and remove eviction.
    let taken = bank.take(0).test("take slot 0")?;
    assert_eq!(taken.head_len(), 128);
    assert!(bank.get(0).is_none());
    bank.remove(last_slot);
    assert!(bank.get(last_slot).is_none());
    assert_eq!(bank.total_resident_bytes(), 0);
    assert!(bank.take(0).is_none());
    Ok(())
}

// ============================================================================
// 2. sample_io.rs + DiskStreamer
// ============================================================================

#[test]
fn sample_io_wav_stereo_and_mono_roundtrip_all_depths() -> Result<(), String> {
    let src_len = 256usize;
    let src_l = make_sine(src_len, 440.0, 0.7);
    let src_r = make_sine(src_len, 660.0, 0.45);

    for depth in [WavBitDepth::Pcm16, WavBitDepth::Pcm24, WavBitDepth::Float32] {
        let tol = match depth {
            WavBitDepth::Pcm16 => 2.5e-4,
            WavBitDepth::Pcm24 => 1.5e-5,
            WavBitDepth::Float32 => 1e-6,
        };
        let expected_bits: u16 = match depth {
            WavBitDepth::Pcm16 => 16,
            WavBitDepth::Pcm24 => 24,
            WavBitDepth::Float32 => 32,
        };

        // Stereo round-trip via encode_wav_stereo_bytes.
        let stereo_bytes = encode_wav_stereo_bytes(&src_l, &src_r, SAMPLE_RATE_HZ, depth);
        let dec = decode_audio_bytes(&stereo_bytes).test("stereo decode")?;
        assert_eq!(dec.format, SampleFormat::Wav);
        assert_eq!(dec.original_sample_rate, SAMPLE_RATE_HZ);
        assert_eq!(dec.original_channels, 2);
        assert_eq!(dec.original_bits_per_sample, expected_bits);
        assert_eq!(dec.sample_rate, SAMPLE_RATE_HZ);
        assert!(!dec.resampled);
        assert_eq!(dec.frame_count(), src_len);
        for i in 0..src_len {
            assert!((dec.left[i] - src_l[i]).abs() <= tol, "L mismatch at {i}");
            assert!((dec.right[i] - src_r[i]).abs() <= tol, "R mismatch at {i}");
        }
        assert!(!dec.overview_peaks.is_empty());

        // DecodedSample -> SampleBuffer conversion carries overview peaks.
        let sb = dec.into_sample_buffer();
        assert_eq!(sb.len(), src_len);
        assert!(!sb.overview_peaks().is_empty());

        // Mono round-trip via hand-built RIFF/WAVE.
        let mono_bytes = mono_wav_bytes(&src_l, SAMPLE_RATE_HZ, depth);
        let mono = decode_wav_bytes(&mono_bytes).test("mono decode")?;
        assert_eq!(mono.format, SampleFormat::Wav);
        assert_eq!(mono.original_channels, 1);
        assert_eq!(mono.original_bits_per_sample, expected_bits);
        assert_eq!(mono.frame_count(), src_len);
        for i in 0..src_len {
            assert!(
                (mono.left[i] - src_l[i]).abs() <= tol,
                "mono L mismatch at {i}"
            );
            assert_eq!(mono.left[i], mono.right[i], "mono must fold identically");
        }
    }
    Ok(())
}

#[test]
fn sample_io_malformed_and_truncated_wav_rejected() -> Result<(), String> {
    let valid = encode_wav_stereo_bytes(
        &[0.0f32; 4],
        &[0.0f32; 4],
        SAMPLE_RATE_HZ,
        WavBitDepth::Pcm16,
    );

    assert_eq!(
        must_err(decode_audio_bytes(&[0u8; 8]), "truncated header")?,
        SampleIoError::TruncatedData
    );
    assert_eq!(
        must_err(decode_audio_bytes(b"RIFF\x00\x00\x00\x00AVI "), "not wave",)?,
        SampleIoError::UnsupportedFormat
    );
    assert_eq!(
        must_err(decode_wav_bytes(&valid[..30]), "truncated fmt")?,
        SampleIoError::InvalidHeader("truncated WAV fmt chunk")
    );
    assert!(decode_wav_bytes(&valid[..8]).is_err());
    assert!(decode_audio_bytes(&valid[..20]).is_err());

    let mut bad_tag = valid.clone();
    bad_tag[20..22].copy_from_slice(&99u16.to_le_bytes());
    assert_eq!(
        must_err(decode_wav_bytes(&bad_tag), "bad tag")?,
        SampleIoError::UnsupportedEncoding("unsupported WAV format/bit-depth")
    );

    let mut zero_channels = valid.clone();
    zero_channels[22..24].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(
        must_err(decode_wav_bytes(&zero_channels), "zero channels")?,
        SampleIoError::InvalidChannelCount(0)
    );

    let mut zero_rate = valid.clone();
    zero_rate[24..28].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        must_err(decode_wav_bytes(&zero_rate), "zero rate")?,
        SampleIoError::InvalidSampleRate(0)
    );

    let mut bad_bits = valid.clone();
    bad_bits[34..36].copy_from_slice(&12u16.to_le_bytes());
    assert_eq!(
        must_err(decode_wav_bytes(&bad_bits), "bad bits")?,
        SampleIoError::UnsupportedEncoding("unsupported WAV format/bit-depth")
    );

    // Missing data chunk.
    let mut no_data = valid.clone();
    no_data.truncate(36);
    assert_eq!(
        must_err(decode_wav_bytes(&no_data), "no data")?,
        SampleIoError::InvalidHeader("missing WAV data chunk")
    );

    // WavFileWriter round-trip through disk.
    let path = std::env::temp_dir().join(format!("sp16_pr15_wav_{}.wav", std::process::id()));
    {
        let mut writer =
            WavFileWriter::create(&path, SAMPLE_RATE_HZ, WavBitDepth::Pcm24).test("create wav")?;
        let left = make_sine(128, 440.0, 0.6);
        let right = make_sine(128, 660.0, 0.4);
        assert_eq!(writer.write_stereo_block(&left, &right).test("write")?, 128);
        assert_eq!(writer.path(), path.as_path());
        assert_eq!(writer.finalize().test("finalize")?, 128);
    }
    let decoded = decode_audio_file(&path).test("decode written wav")?;
    assert_eq!(decoded.format, SampleFormat::Wav);
    assert_eq!(decoded.original_bits_per_sample, 24);
    assert_eq!(decoded.frame_count(), 128);
    assert!(peak_abs(&decoded.left) > 0.5);
    let _ = fs::remove_file(&path);
    Ok(())
}

#[test]
fn sample_io_disk_streamer_prefill_read_seek_and_stop() -> Result<(), String> {
    let total = 8192usize;
    let left: std::sync::Arc<[f32]> = (0..total).map(|i| i as f32).collect::<Vec<_>>().into();
    let right: std::sync::Arc<[f32]> = (0..total).map(|i| -(i as f32)).collect::<Vec<_>>().into();
    let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 2048)
        .test("spawn DiskStreamer")?;
    assert_eq!(streamer.total_frames(), total);
    assert!(streamer.ring_capacity() >= 2048);
    assert!(!streamer.is_playing());

    streamer.start(false);
    assert!(streamer.is_playing());
    assert!(
        wait_until(Duration::from_secs(2), || streamer.available_frames()
            >= 512),
        "DiskStreamer did not prefill"
    );

    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    assert_eq!(streamer.read_stereo_block(&mut l, &mut r), BLOCK_FRAMES);
    assert!((l[0] - 0.0).abs() < 1e-3);
    assert!((l[1] - 1.0).abs() < 1e-3);
    assert!((r[1] + 1.0).abs() < 1e-3);
    assert!(streamer.streamed_frames() >= BLOCK_FRAMES as u64);

    // Stop and drain the prefilled ring deterministically.
    streamer.stop();
    assert!(!streamer.is_playing());
    assert!(wait_until(Duration::from_secs(1), || {
        let mut dl = [0.0f32; BLOCK_FRAMES];
        let mut dr = [0.0f32; BLOCK_FRAMES];
        streamer.read_stereo_block(&mut dl, &mut dr) == 0
    }));

    // Seek while stopped, then resume: first frame must come from frame 4096.
    streamer.seek_frame(4096);
    streamer.start(false);
    assert!(wait_until(Duration::from_secs(2), || {
        streamer.available_frames() >= BLOCK_FRAMES
    }));
    let n = streamer.read_stereo_block(&mut l, &mut r);
    assert_eq!(n, BLOCK_FRAMES);
    assert!((l[0] - 4096.0).abs() < 1e-3, "seeked frame was {}", l[0]);
    assert!((r[0] + 4096.0).abs() < 1e-3, "seeked frame R was {}", r[0]);

    // EOF on a short one-shot stream.
    let short_left: std::sync::Arc<[f32]> = vec![0.25f32; 256].into_boxed_slice().into();
    let short_right = short_left.clone();
    let short = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: short_left,
            right: short_right,
        },
        256,
    )
    .test("spawn short DiskStreamer")?;
    short.start(false);
    assert!(wait_until(Duration::from_secs(2), || {
        short.available_frames() >= 256
    }));
    let mut sl = [0.0f32; 256];
    let mut sr = [0.0f32; 256];
    assert_eq!(short.read_stereo_block(&mut sl, &mut sr), 256);
    assert!(wait_until(Duration::from_secs(2), || short.is_eof()));
    short.stop();
    assert!(!short.is_playing());

    streamer.stop();
    assert!(!streamer.is_playing());
    Ok(())
}

// ============================================================================
// 3. fx_pool.rs
// ============================================================================

#[test]
fn fx_pool_64_cap_exhaustion_deallocate_bypass_and_swap() -> Result<(), String> {
    let mut pool = ActiveTrackFxPool::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    assert!(pool.assign_slot(r0, t0, 0, StockFxKind::Filter).is_ok());
    assert!(pool.assign_slot(r0, t0, 1, StockFxKind::Delay).is_ok());
    assert!(pool.assign_slot(r0, t0, 2, StockFxKind::Drive).is_ok());
    assert_eq!(pool.active_count(), 3);
    assert_eq!(pool.slot_kind(r0, t0, 0), Some(StockFxKind::Filter));
    assert_eq!(pool.slot_kind(r0, t0, 1), Some(StockFxKind::Delay));
    assert_eq!(pool.slot_kind(r0, t0, 2), Some(StockFxKind::Drive));

    // Bypass toggles only the target slot.
    assert!(pool.set_slot_bypass(r0, t0, 1, true));
    assert_eq!(pool.slot_bypassed(r0, t0, 1), Some(true));
    assert_eq!(pool.slot_bypassed(r0, t0, 0), Some(false));
    assert!(pool.set_slot_bypass(r0, t0, 1, false));
    assert_eq!(pool.slot_bypassed(r0, t0, 1), Some(false));
    assert!(!pool.set_slot_bypass(r0, t0, 3, true));
    assert_eq!(pool.slot_bypassed(r0, t0, 3), None);

    // Deallocation frees the pool slot and clears the binding.
    assert!(pool.remove_slot(r0, t0, 1));
    assert_eq!(pool.active_count(), 2);
    assert_eq!(pool.slot_kind(r0, t0, 1), None);
    assert!(!pool.remove_slot(r0, t0, 1));
    assert!(!pool.remove_slot(r0, t0, 3));
    assert!(pool.assign_slot(r0, t0, 1, StockFxKind::Reverb).is_ok());
    assert_eq!(pool.active_count(), 3);
    assert_eq!(pool.slot_kind(r0, t0, 1), Some(StockFxKind::Reverb));

    // Swap slots 0 and 2; same/invalid slots rejected.
    assert!(pool.swap_track_fx_slots(r0, t0, 0, 2).is_ok());
    assert_eq!(pool.slot_kind(r0, t0, 0), Some(StockFxKind::Drive));
    assert_eq!(pool.slot_kind(r0, t0, 2), Some(StockFxKind::Filter));
    assert_eq!(
        pool.swap_track_fx_slots(r0, t0, 1, 1),
        Err(FxPoolError::SameSlot)
    );
    assert_eq!(
        pool.swap_track_fx_slots(r0, t0, 0, 3),
        Err(FxPoolError::InvalidSlotIndex)
    );

    // Saturate all 64 pooled slots, verify 65th fails without corrupting any binding.
    let mut cap_pool = ActiveTrackFxPool::new();
    for idx in 0..TRACK_FX_POOL_CAPACITY {
        let rack = RackId::clamped((idx / 16) as u8);
        let track = TrackId::clamped((idx % 16) as u8);
        assert!(cap_pool
            .assign_slot(rack, track, 0, StockFxKind::Filter)
            .is_ok());
    }
    assert_eq!(cap_pool.active_count(), TRACK_FX_POOL_CAPACITY);
    assert_eq!(cap_pool.slot_kind(r0, t0, 0), Some(StockFxKind::Filter));
    assert_eq!(
        cap_pool.assign_slot(
            RackId::from_const(15),
            TrackId::from_const(15),
            2,
            StockFxKind::Reverb
        ),
        Err(FxPoolError::PoolExhausted)
    );
    assert_eq!(cap_pool.active_count(), TRACK_FX_POOL_CAPACITY);

    // Free one and re-allocate it cleanly.
    assert!(cap_pool.remove_slot(r0, t0, 0));
    assert_eq!(cap_pool.active_count(), TRACK_FX_POOL_CAPACITY - 1);
    assert!(cap_pool
        .assign_slot(
            RackId::from_const(15),
            TrackId::from_const(15),
            2,
            StockFxKind::Reverb
        )
        .is_ok());
    assert_eq!(cap_pool.active_count(), TRACK_FX_POOL_CAPACITY);
    assert_eq!(
        cap_pool.slot_kind(RackId::from_const(15), TrackId::from_const(15), 2),
        Some(StockFxKind::Reverb)
    );
    Ok(())
}

#[test]
fn fx_pool_delay_buffer_pool_exhaustion_and_release() -> Result<(), String> {
    let pool = DelayBufferPool::new(DELAY_4S_POOL_CAPACITY);
    assert_eq!(pool.capacity(), DELAY_4S_POOL_CAPACITY);
    assert_eq!(DelayBufferPool::new(999).capacity(), DELAY_4S_POOL_CAPACITY);

    let mut acquired = Vec::with_capacity(DELAY_4S_POOL_CAPACITY);
    for _ in 0..DELAY_4S_POOL_CAPACITY {
        let idx = pool.acquire().test("free delay buffer")?;
        assert!((idx as usize) < DELAY_4S_POOL_CAPACITY);
        assert!(!acquired.contains(&idx), "duplicate delay index {idx}");
        acquired.push(idx);
    }
    assert_eq!(pool.acquire(), None);

    let freed = acquired[3];
    pool.release(freed);
    assert_eq!(pool.acquire(), Some(freed));
    assert_eq!(pool.acquire(), None);

    let got = pool.with_buffer_lockfree(freed, |buf| {
        buf.reset();
        buf.capacity()
    });
    assert!(got.is_some_and(|cap| cap > 0));
    assert_eq!(pool.with_buffer_lockfree(200, |_| ()), None);
    pool.release(200);
    pool.reset_all();
    pool.release(freed);
    assert!(pool.acquire().is_some());
    Ok(())
}

#[test]
fn fx_pool_bus_fx_slot_processes_all_stock_and_studio_kinds() -> Result<(), String> {
    let delay_pool = DelayBufferPool::new(1);
    let mut slot = BusFxSlot::new_preallocated();
    assert!(!slot.is_occupied());
    assert_eq!(slot.kind(), None);
    assert_eq!(slot.studio_kind(), None);
    assert_eq!(slot.processor_kind(), None);
    assert!(slot.tail_state().is_sleeping());
    assert!(!slot.set_bypass(true));
    assert!(!slot.set_params(FxParams::default()));
    assert!(!slot.remove());

    let make_block = || {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let s = 0.35 * (TAU * 330.0 * (i as f32) / SAMPLE_RATE_F32).sin();
            l[i] = s;
            r[i] = s * 0.5;
        }
        (l, r)
    };

    for kind in StockFxKind::ALL {
        slot.assign(kind);
        assert!(slot.is_occupied());
        assert_eq!(slot.kind(), Some(kind));
        assert_eq!(slot.studio_kind(), None);
        assert_eq!(slot.processor_kind(), Some(FxSlotKind::Stock(kind)));
        let db = delay_pool.acquire().test("delay slot")?;
        slot.set_delay_buf_idx(Some(db));
        assert_eq!(slot.delay_buf_idx(), Some(db));

        let (mut l, mut r) = make_block();
        slot.process_block_with_delay_pool(&mut l, &mut r, None, Some(&delay_pool));
        for &s in l.iter().chain(r.iter()) {
            assert!(is_strictly_clean(s), "stock {kind:?} dirty sample {s}");
        }
        delay_pool.release(db);
        slot.set_delay_buf_idx(None);
    }

    // Bypass passes the block through untouched.
    slot.assign(StockFxKind::Filter);
    assert!(slot.set_bypass(true));
    assert!(slot.is_bypassed());
    let (mut bl, mut br) = make_block();
    let orig_l = bl;
    let orig_r = br;
    slot.process_block(&mut bl, &mut br);
    assert_eq!(bl, orig_l);
    assert_eq!(br, orig_r);
    assert!(slot.tail_state().is_sleeping());
    assert!(slot.set_bypass(false));
    assert!(slot.remove());
    assert!(!slot.is_occupied());
    assert!(!slot.remove());

    for kind in StudioFxKind::ALL {
        slot.assign_studio(kind);
        assert!(slot.is_occupied());
        assert_eq!(slot.kind(), None);
        assert_eq!(slot.studio_kind(), Some(kind));
        assert_eq!(slot.processor_kind(), Some(FxSlotKind::Studio(kind)));
        let db = delay_pool.acquire().test("studio delay slot")?;
        slot.set_delay_buf_idx(Some(db));

        let (mut l, mut r) = make_block();
        slot.process_block_with_delay_pool(&mut l, &mut r, None, Some(&delay_pool));
        for &s in l.iter().chain(r.iter()) {
            assert!(is_strictly_clean(s), "studio {kind:?} dirty sample {s}");
        }
        delay_pool.release(db);
        slot.set_delay_buf_idx(None);
    }
    Ok(())
}

// ============================================================================
// 4. clap.rs
// ============================================================================

#[test]
fn clap_elf_preflight_accepts_armhf_and_rejects_invalid_headers() -> Result<(), String> {
    let valid = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    let info = validate_armhf_clap_elf(&valid).test("valid armhf ELF")?;
    assert_eq!(info.e_type, ET_DYN);
    assert_eq!(info.e_machine, EM_ARM);
    assert!(info.has_hard_float_abi);
    assert!(info.has_clap_entry);
    assert_eq!(info.dynsym_count, 2);

    // ELF64 rejected.
    let elf64 = build_test_clap_elf(2, ET_DYN, EM_ARM, EF_ARM_EABI_VER5, &["clap_entry"]);
    assert_eq!(
        validate_armhf_clap_elf(&elf64),
        Err(ClapPreflightError::UnsupportedClass(2))
    );

    // Wrong architecture rejected.
    let x86 = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        3,
        EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&x86),
        Err(ClapPreflightError::UnsupportedMachine(3))
    );

    // Truncated header and truncated section table.
    assert_eq!(
        validate_armhf_clap_elf(&valid[..20]),
        Err(ClapPreflightError::TruncatedHeader)
    );
    assert_eq!(
        validate_armhf_clap_elf(&valid[..valid.len() - 10]),
        Err(ClapPreflightError::MalformedSectionTable)
    );

    // Bad magic, endianness, ident version.
    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(b"NOPE");
    assert_eq!(
        validate_armhf_clap_elf(&bad_magic),
        Err(ClapPreflightError::InvalidMagic)
    );

    let mut bad_endian = valid.clone();
    bad_endian[5] = 2;
    assert_eq!(
        validate_armhf_clap_elf(&bad_endian),
        Err(ClapPreflightError::UnsupportedEndianness(2))
    );

    let mut bad_ident_ver = valid.clone();
    bad_ident_ver[6] = 2;
    assert_eq!(
        validate_armhf_clap_elf(&bad_ident_ver),
        Err(ClapPreflightError::InvalidVersion(2))
    );

    // Wrong ELF type and missing hard-float ABI.
    let mut bad_type = valid.clone();
    bad_type[16..18].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        validate_armhf_clap_elf(&bad_type),
        Err(ClapPreflightError::UnsupportedType(2))
    );

    let softfp = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&softfp),
        Err(ClapPreflightError::MissingHardFloatAbi(
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT
        ))
    );

    // Missing clap_entry and forbidden interposition export.
    let missing_entry = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["not_clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&missing_entry),
        Err(ClapPreflightError::MissingClapEntry)
    );
    let hijack = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry", "malloc"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&hijack),
        Err(ClapPreflightError::ForbiddenExportSymbol)
    );
    Ok(())
}

#[test]
fn clap_host_pool_load_process_note_events_params_and_quarantine() -> Result<(), String> {
    let pool = ClapHostPool::new();
    assert_eq!(pool.capacity(), MAX_CLAP_SLOTS);
    assert_eq!(pool.active_count(), 0);

    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let synth_binding = ClapSlotBinding::TrackInstrument {
        rack: r0,
        track: t0,
    };
    let gain_binding = ClapSlotBinding::Fx(FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: FxSlotId::from_const(0),
    });
    let send_binding = ClapSlotBinding::Fx(FxSlotTarget::SendBus {
        bus: SendBusId::from_const(0),
        slot: FxSlotId::from_const(0),
    });
    let master_binding = ClapSlotBinding::Fx(FxSlotTarget::Master {
        slot: FxSlotId::from_const(1),
    });

    assert!(pool
        .insert(
            synth_binding,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            gain_binding,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            send_binding,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            master_binding,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
        )
        .is_some());
    assert_eq!(pool.active_count(), 4);
    assert_eq!(pool.rack_active_count(r0), 2);
    assert!(pool.find_binding(synth_binding).is_some());
    assert!(pool.find_binding(gain_binding).is_some());
    assert!(pool.find_binding(send_binding).is_some());
    assert!(pool.find_binding(master_binding).is_some());
    assert!(pool
        .find_binding(ClapSlotBinding::TrackInstrument {
            rack: RackId::from_const(15),
            track: TrackId::from_const(15),
        })
        .is_none());

    // note_on -> process produces audible output.
    assert!(pool
        .with_slot_lockfree(synth_binding, |rt| rt.note_on(69, 0.9))
        .is_some());
    assert!(!pool.all_rack_tails_sleeping(r0));
    let (outcome, peak) = pool
        .with_slot_lockfree(synth_binding, |rt| {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            let out = rt.process_block_with_elapsed_us(&mut l, &mut r, 80);
            (out, peak_abs(&l).max(peak_abs(&r)))
        })
        .test("synth slot present")?;
    assert!(outcome.processed && !outcome.dry_passthrough);
    assert!(peak > 0.01);

    // note_off releases the gate; tail sleeps after a few blocks.
    assert!(pool
        .with_slot_lockfree(synth_binding, |rt| rt.note_off(69))
        .is_some());
    for _ in 0..4 {
        let _ = pool.with_slot_lockfree(synth_binding, |rt| {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            rt.process_block_with_elapsed_us(&mut l, &mut r, 80)
        });
    }
    assert!(pool.all_rack_tails_sleeping(r0));

    // Remote-control param change on gain FX.
    assert!(pool.set_param(gain_binding, 0, 1.0));
    assert!(pool.set_params(gain_binding, [1.0, 0.5, 0.5, 0.5, 0.5, 1.0]));
    let gain_out = pool
        .with_slot_lockfree(gain_binding, |rt| {
            let mut l = [0.25f32; BLOCK_FRAMES];
            let mut r = [0.25f32; BLOCK_FRAMES];
            let out = rt.process_block_with_elapsed_us(&mut l, &mut r, 50);
            (out, l[0], r[0])
        })
        .test("gain slot present")?;
    assert!(gain_out.0.processed && !gain_out.0.dry_passthrough);
    assert!((gain_out.1 - 0.5).abs() < 1e-4, "gain L {}", gain_out.1);
    assert!((gain_out.2 - 0.5).abs() < 1e-4, "gain R {}", gain_out.2);

    // Bypass -> dry passthrough.
    assert!(pool.set_bypass(gain_binding, true));
    let bypassed = pool
        .with_slot_lockfree(gain_binding, |rt| {
            let mut l = [0.2f32; BLOCK_FRAMES];
            let mut r = [0.2f32; BLOCK_FRAMES];
            let out = rt.process_block_with_elapsed_us(&mut l, &mut r, 50);
            (out, l[0], r[0])
        })
        .test("gain slot present")?;
    assert!(bypassed.0.dry_passthrough && !bypassed.0.processed);
    assert_eq!(bypassed.1, 0.2);
    assert!(pool.set_bypass(gain_binding, false));

    // Fault quarantine: 3 consecutive overruns -> auto-bypass, dry fallback, ledger charge.
    let r1 = RackId::from_const(1);
    let fault_binding = ClapSlotBinding::TrackInstrument {
        rack: r1,
        track: TrackId::from_const(0),
    };
    let fault_id = "org.test.pool.overrun";
    assert!(pool
        .insert(
            fault_binding,
            ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
                fault_id,
                ClapFaultMode::BlockOverrunUs(2_000),
            ))),
        )
        .is_some());
    for blk in 0..CLAP_CONSECUTIVE_OVERRUN_LIMIT {
        let (out, sample, quarantined, reason) = pool
            .with_slot_lockfree(fault_binding, |rt| {
                let mut l = [0.6f32; BLOCK_FRAMES];
                let mut r = [0.6f32; BLOCK_FRAMES];
                let out = rt.process_block(&mut l, &mut r);
                (out, l[0], rt.is_quarantined(), rt.quarantine_reason())
            })
            .test("fault slot present")?;
        if blk + 1 < CLAP_CONSECUTIVE_OVERRUN_LIMIT {
            assert!(!quarantined);
            assert!(out.processed && !out.dry_passthrough);
        } else {
            assert!(out.newly_quarantined);
            assert!(out.dry_passthrough);
            assert!(quarantined);
            assert_eq!(
                reason,
                Some(sp16_audio::ClapQuarantineReason::ConsecutiveOverruns {
                    count: CLAP_CONSECUTIVE_OVERRUN_LIMIT,
                })
            );
            assert_eq!(sample, 0.6);
        }
    }

    let budget = MemoryBudget::new();
    let mut ledger = ClapQuarantineLedger::new();
    assert_eq!(ledger.total_charged_bytes(), 0);
    let moved = pool.sweep_quarantined(&mut ledger, &budget, 1024);
    assert_eq!(moved, 1);
    assert!(ledger.is_quarantined(fault_id));
    assert_eq!(ledger.quarantined_count(), 1);
    assert_eq!(ledger.immortal_handle_count(), 1);
    assert_eq!(ledger.total_charged_bytes(), 1024);

    // Remove releases the binding.
    let before = pool.active_count();
    assert!(pool.remove(synth_binding).is_some());
    assert_eq!(pool.active_count(), before - 1);
    assert!(pool.find_binding(synth_binding).is_none());
    assert!(pool.remove(synth_binding).is_none());

    // Rack-local slot capacity cap across the global 32-slot ceiling.
    let cap_pool = ClapHostPool::new();
    for r in 0..sp16_core::RACK_COUNT as u8 {
        for t in 0..2u8 {
            let binding = ClapSlotBinding::TrackInstrument {
                rack: RackId::clamped(r),
                track: TrackId::clamped(t),
            };
            let runtime =
                ClapSlotRuntime::new(Box::new(ClapSynthOsc::new(format!("org.test.cap.{r}.{t}"))));
            assert!(cap_pool.insert(binding, runtime).is_some());
        }
    }
    assert_eq!(cap_pool.active_count(), MAX_CLAP_SLOTS);
    let extra_binding = ClapSlotBinding::TrackInstrument {
        rack: RackId::from_const(0),
        track: TrackId::from_const(2),
    };
    assert!(cap_pool
        .insert(
            extra_binding,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_none());
    assert_eq!(cap_pool.active_count(), MAX_CLAP_SLOTS);
    let free_binding = ClapSlotBinding::TrackInstrument {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
    };
    assert!(cap_pool.remove(free_binding).is_some());
    assert_eq!(cap_pool.active_count(), MAX_CLAP_SLOTS - 1);
    assert!(cap_pool
        .insert(
            extra_binding,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_some());
    assert_eq!(cap_pool.active_count(), MAX_CLAP_SLOTS);
    let _ = Path::new(".");
    Ok(())
}

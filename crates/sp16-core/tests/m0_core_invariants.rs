use std::sync::{Arc, Barrier};
use std::thread;

use sp16_core::budget::{
    CLAP_POOL_MAX_BYTES, CORE_POOL_MAX_BYTES, FX_POOL_MAX_BYTES, IMPORT_POOL_MAX_BYTES,
    SAMPLE_POOL_MAX_BYTES, UI_POOL_MAX_BYTES, UNDO_POOL_MAX_BYTES,
};
use sp16_core::focus::{PAD_MODE_SHIFT, RACK_LAYER_SHIFT, RACK_SHIFT, TRACK_SHIFT};
use sp16_core::{
    crc16_x25, modifier, unswab32_rx, validate_gesture_rules, validate_no_home_timers, BudgetError,
    BudgetPool, ControlId, Dac7811Code, DimLevel, Dsx1128Debouncer, FocusContext, FxSlotId,
    FxSlotTarget, GestureRule, GestureTrigger, InputRouter, LampFrame, LedLevel, MemoryBudget,
    PadMode, PanelRxError, PanelRxFrame, PanelTxFrame, PatternId, PowerKeyDebouncer, PowerKeyEvent,
    RackId, RackLayer, RawTouchSample, RtFocusSnapshot, RtFocusWord, ScreenId, SendBusId, StepIdx,
    SurfaceAction, TouchCalError, TouchCalibration, TouchEvent, TouchPoint, TrackId, APP_MAX_BYTES,
    DAC7811_CTRL_LOAD, DAC7811_MAX_CODE, DAC7811_MIN_CODE, DEBOUNCE_SAMPLES, EPOCH_MASK, EPOCH_MAX,
    EPOCH_SHIFT, FX_SLOT_COUNT, GESTURE_RULES, JUMP_MAX, MIB, MIN_CAL_DET, MIN_CAL_RAW_SPAN,
    PADS_CAPTURED_BIT, PADS_SILENT_BIT, PAD_MODE_MASK, PANEL_CRC_LEN, PANEL_FRAME_LEN,
    PANEL_FRAME_WORDS, PANEL_LED_COUNT, PANEL_RX_HEADER, PANEL_TICK_MS, PANEL_TX_DIMMER_IDX,
    PANEL_TX_HARD_MUTE_IDX, PANEL_TX_HEADER, PANEL_TX_HEARTBEAT_IDX, PANEL_TX_STANDBY_ACK_IDX,
    PANEL_TX_SYNC_IDX, PANEL_TX_SYNC_MARKER, PATTERN_COUNT, POWER_DEBOUNCE_FRAMES,
    POWER_SHEET_HOLD_MS, PPQ_PER_QUARTER, RACK_COUNT, RACK_LAYER_MASK, RACK_MASK,
    RAW_IDLE_THRESHOLD, RAW_TOUCH_MAX, SCREEN_HEIGHT, SCREEN_MAX_X, SCREEN_MAX_Y, SCREEN_WIDTH,
    SEND_BUS_COUNT, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX, STEP_COUNT, TOTAL_DDR3_BYTES,
    TRACK_COUNT, TRACK_MASK, TX_HARD_MUTE_FRAME, TX_HARD_MUTE_FRAME_SWAB32,
};

fn build_valid_rx_frame(power_pressed: bool, hard_mute_echo: bool) -> [u8; PANEL_FRAME_LEN] {
    let mut raw = [0u8; PANEL_FRAME_LEN];
    raw[0] = PANEL_RX_HEADER;
    raw[1] = 0xFF;
    raw[2] = 0xFF;
    raw[3] = 0xFF;
    raw[4] = 0xFF;
    raw[5] = if power_pressed { !0x10u8 } else { 0xFF };
    raw[62] = u8::from(hard_mute_echo);
    seal_rx_crc(&mut raw);
    raw
}

fn seal_rx_crc(raw: &mut [u8; PANEL_FRAME_LEN]) {
    let crc = crc16_x25(&raw[..PANEL_CRC_LEN]);
    raw[124] = (crc & 0xFF) as u8;
    raw[125] = (crc >> 8) as u8;
}

fn swab32_bytes(bytes: &[u8; PANEL_FRAME_LEN]) -> [u32; PANEL_FRAME_WORDS] {
    let mut words = [0u32; PANEL_FRAME_WORDS];
    for (i, slot) in words.iter_mut().enumerate() {
        let base = i * 4;
        *slot = u32::from_be_bytes([
            bytes[base],
            bytes[base + 1],
            bytes[base + 2],
            bytes[base + 3],
        ]);
    }
    words
}

// ---------------------------------------------------------------------------
// 1. Bounded IDs (`ids.rs`)
// ---------------------------------------------------------------------------

#[test]
fn bounded_ids_cover_every_boundary_const_clamp_and_index() {
    assert_eq!(RACK_COUNT, 16);
    assert_eq!(TRACK_COUNT, 16);
    assert_eq!(PATTERN_COUNT, 16);
    assert_eq!(FX_SLOT_COUNT, 4);
    assert_eq!(SEND_BUS_COUNT, 4);
    assert_eq!(STEP_COUNT, 64);
    assert_eq!(PPQ_PER_QUARTER, 960);

    // RackId (0..=15)
    assert_eq!(RackId::ZERO.get(), 0);
    assert_eq!(RackId::default(), RackId::ZERO);
    assert_eq!(RackId::from_const(15).get(), 15);
    assert_eq!(RackId::from_const(7).index(), 7);
    for v in 0..=15u8 {
        assert_eq!(RackId::new(v).map(RackId::get), Some(v));
        assert_eq!(RackId::new(v).map(RackId::index), Some(usize::from(v)));
        assert_eq!(RackId::clamped(v).get(), v);
    }
    assert_eq!(RackId::new(16), None);
    assert_eq!(RackId::new(255), None);
    assert_eq!(RackId::clamped(16).get(), 15);
    assert_eq!(RackId::clamped(255).get(), 15);

    // TrackId (0..=15)
    assert_eq!(TrackId::ZERO.get(), 0);
    assert_eq!(TrackId::default(), TrackId::ZERO);
    assert_eq!(TrackId::from_const(15).index(), 15);
    for v in 0..=15u8 {
        assert_eq!(TrackId::new(v).map(TrackId::get), Some(v));
        assert_eq!(TrackId::clamped(v).get(), v);
    }
    assert_eq!(TrackId::new(16), None);
    assert_eq!(TrackId::clamped(16).get(), 15);
    assert_eq!(TrackId::clamped(200).get(), 15);

    // PatternId (0..=15)
    assert_eq!(PatternId::ZERO.get(), 0);
    assert_eq!(PatternId::from_const(11).index(), 11);
    for v in 0..=15u8 {
        assert_eq!(PatternId::new(v).map(PatternId::get), Some(v));
        assert_eq!(PatternId::clamped(v).get(), v);
    }
    assert_eq!(PatternId::new(16), None);
    assert_eq!(PatternId::clamped(17).get(), 15);

    // FxSlotId (0..=3)
    assert_eq!(FxSlotId::ZERO.get(), 0);
    assert_eq!(FxSlotId::from_const(3).index(), 3);
    for v in 0..=3u8 {
        assert_eq!(FxSlotId::new(v).map(FxSlotId::get), Some(v));
        assert_eq!(FxSlotId::clamped(v).get(), v);
    }
    assert_eq!(FxSlotId::new(4), None);
    assert_eq!(FxSlotId::clamped(4).get(), 3);
    assert_eq!(FxSlotId::clamped(99).get(), 3);

    // SendBusId (0..=3)
    assert_eq!(SendBusId::ZERO.get(), 0);
    assert_eq!(SendBusId::from_const(2).index(), 2);
    for v in 0..=3u8 {
        assert_eq!(SendBusId::new(v).map(SendBusId::get), Some(v));
        assert_eq!(SendBusId::clamped(v).get(), v);
    }
    assert_eq!(SendBusId::new(4), None);
    assert_eq!(SendBusId::clamped(4).get(), 3);

    // StepIdx (0..=63)
    assert_eq!(StepIdx::ZERO.get(), 0);
    assert_eq!(StepIdx::from_const(63).index(), 63);
    for v in 0..=63u8 {
        assert_eq!(StepIdx::new(v).map(StepIdx::get), Some(v));
        assert_eq!(StepIdx::clamped(v).get(), v);
    }
    assert_eq!(StepIdx::new(64), None);
    assert_eq!(StepIdx::new(255), None);
    assert_eq!(StepIdx::clamped(64).get(), 63);
    assert_eq!(StepIdx::clamped(255).get(), 63);
}

// ---------------------------------------------------------------------------
// 2. MemoryBudget (`budget.rs`)
// ---------------------------------------------------------------------------

#[test]
fn memory_budget_all_pools_exact_ceiling_drop_release_and_overflow() {
    assert_eq!(MIB, 1024 * 1024);
    assert_eq!(TOTAL_DDR3_BYTES, 1024 * MIB);
    assert_eq!(APP_MAX_BYTES, 832 * MIB);
    assert_eq!(BudgetPool::COUNT, 7);

    let expected_pools = [
        (BudgetPool::SamplePool, 0usize, SAMPLE_POOL_MAX_BYTES),
        (BudgetPool::Clap, 1usize, CLAP_POOL_MAX_BYTES),
        (BudgetPool::Undo, 2usize, UNDO_POOL_MAX_BYTES),
        (BudgetPool::Fx, 3usize, FX_POOL_MAX_BYTES),
        (BudgetPool::Import, 4usize, IMPORT_POOL_MAX_BYTES),
        (BudgetPool::Ui, 5usize, UI_POOL_MAX_BYTES),
        (BudgetPool::Core, 6usize, CORE_POOL_MAX_BYTES),
    ];
    let mut sum = 0usize;
    for (pool, idx, ceiling) in expected_pools {
        assert_eq!(pool.index(), idx);
        assert_eq!(pool.ceiling_bytes(), ceiling);
        sum += ceiling;
    }
    assert_eq!(sum, APP_MAX_BYTES);

    let budget = MemoryBudget::default();
    assert_eq!(budget.total_used(), 0);

    // Reserve every pool to its exact ceiling simultaneously -> total_used == 832 MiB.
    {
        let mut guards = Vec::new();
        let mut expected_total = 0usize;
        for (pool, _idx, ceiling) in expected_pools {
            assert_eq!(budget.remaining(pool), ceiling);
            let res = budget.try_reserve(pool, ceiling);
            assert!(res.is_ok());
            if let Ok(guard) = res {
                assert_eq!(guard.pool(), pool);
                assert_eq!(guard.bytes(), ceiling);
                expected_total += ceiling;
                assert_eq!(budget.used(pool), ceiling);
                assert_eq!(budget.remaining(pool), 0);
                assert_eq!(budget.total_used(), expected_total);

                // Even 1 extra byte must fail with PoolCeilingExceeded.
                assert_eq!(
                    budget.try_reserve(pool, 1).err(),
                    Some(BudgetError::PoolCeilingExceeded {
                        pool,
                        requested: 1,
                        available: 0,
                    })
                );
                // Zero bytes still succeeds when full.
                let zero = budget.try_reserve(pool, 0);
                assert!(zero.is_ok());
                if let Ok(zg) = zero {
                    assert_eq!(zg.bytes(), 0);
                }
                guards.push(guard);
            }
        }
        assert_eq!(budget.total_used(), APP_MAX_BYTES);

        // Drop only the Core pool guard (last) and verify partial release.
        let popped = guards.pop();
        assert!(popped.is_some());
        drop(popped);
        assert_eq!(budget.used(BudgetPool::Core), 0);
        assert_eq!(budget.remaining(BudgetPool::Core), CORE_POOL_MAX_BYTES);
        assert_eq!(budget.total_used(), APP_MAX_BYTES - CORE_POOL_MAX_BYTES);
    }

    // All guards dropped -> everything back to 0.
    assert_eq!(budget.total_used(), 0);
    for (pool, _idx, ceiling) in expected_pools {
        assert_eq!(budget.used(pool), 0);
        assert_eq!(budget.remaining(pool), ceiling);
    }

    // Arithmetic overflow with non-zero prior usage must not corrupt counters.
    let seed = budget.try_reserve(BudgetPool::Undo, 1024);
    assert!(seed.is_ok());
    assert_eq!(
        budget.try_reserve(BudgetPool::Undo, usize::MAX - 512).err(),
        Some(BudgetError::ArithmeticOverflow)
    );
    assert_eq!(budget.used(BudgetPool::Undo), 1024);
    assert_eq!(
        budget.remaining(BudgetPool::Undo),
        UNDO_POOL_MAX_BYTES - 1024
    );
    assert_eq!(budget.total_used(), 1024);
    drop(seed);
    assert_eq!(budget.total_used(), 0);
}

#[test]
fn memory_budget_concurrent_cas_stress_returns_to_zero() {
    const WORKERS: usize = 4;
    const CHUNK_BYTES: usize = 16 * MIB;
    const ITERS: usize = 32;

    let budget = Arc::new(MemoryBudget::new());
    let barrier = Arc::new(Barrier::new(WORKERS));
    let mut handles = Vec::new();
    for _worker in 0..WORKERS {
        let b = Arc::clone(&budget);
        let bar = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut guards = Vec::new();
            let mut reserved = 0usize;
            for _ in 0..ITERS {
                bar.wait();
                match b.try_reserve(BudgetPool::SamplePool, CHUNK_BYTES) {
                    Ok(guard) => {
                        assert_eq!(guard.pool(), BudgetPool::SamplePool);
                        assert_eq!(guard.bytes(), CHUNK_BYTES);
                        reserved += CHUNK_BYTES;
                        guards.push(guard);
                    }
                    Err(BudgetError::PoolCeilingExceeded {
                        pool, requested, ..
                    }) => {
                        assert_eq!(pool, BudgetPool::SamplePool);
                        assert_eq!(requested, CHUNK_BYTES);
                    }
                    Err(other) => assert!(
                        matches!(
                            other,
                            BudgetError::GlobalCeilingExceeded { .. }
                                | BudgetError::ArithmeticOverflow
                        ),
                        "unexpected budget error: {other:?}"
                    ),
                }
                bar.wait();
            }
            assert_eq!(guards.iter().map(|g| g.bytes()).sum::<usize>(), reserved);
            assert!(b.used(BudgetPool::SamplePool) <= SAMPLE_POOL_MAX_BYTES);
            assert_eq!(b.total_used(), b.used(BudgetPool::SamplePool));
            bar.wait();
            reserved
        }));
    }
    let mut total_reserved = 0usize;
    let mut all_joined = true;
    for h in handles {
        match h.join() {
            Ok(reserved) => total_reserved += reserved,
            Err(_) => all_joined = false,
        }
    }
    assert!(all_joined, "worker thread panicked");
    assert_eq!(total_reserved, SAMPLE_POOL_MAX_BYTES);
    assert_eq!(budget.used(BudgetPool::SamplePool), 0);
    assert_eq!(budget.total_used(), 0);
}

// ---------------------------------------------------------------------------
// 3. FocusContext & RtFocusWord (`focus.rs`)
// ---------------------------------------------------------------------------

#[test]
fn rt_focus_word_exercises_every_bit_mode_layer_and_epoch_wrap() {
    assert_eq!(PadMode::default(), PadMode::TrackTrigger);
    assert_eq!(RackLayer::default(), RackLayer::Sample);

    let all_modes = [
        PadMode::TrackTrigger,
        PadMode::Mute,
        PadMode::Chromatic,
        PadMode::Slice,
        PadMode::StepSelect,
        PadMode::Scene,
        PadMode::Pattern,
        PadMode::RackSelect,
    ];
    for (idx, &mode) in all_modes.iter().enumerate() {
        assert_eq!(mode.as_u8(), idx as u8);
        assert_eq!(PadMode::from_bits(idx as u8), mode);
        assert_eq!(PadMode::from_bits((idx as u8) | 0xF8), mode);
    }

    let all_layers = [
        RackLayer::Sample,
        RackLayer::Synth,
        RackLayer::Fx,
        RackLayer::Mod,
    ];
    for (idx, &layer) in all_layers.iter().enumerate() {
        assert_eq!(layer.as_u8(), idx as u8);
        assert_eq!(RackLayer::from_bits(idx as u8), layer);
        assert_eq!(RackLayer::from_bits((idx as u8) | 0xFC), layer);
    }

    // Isolate each field in the 32-bit packed word to kill any shift/mask mutant.
    for r in 0..=15u8 {
        let snap = RtFocusSnapshot {
            focused_rack: RackId::clamped(r),
            ..RtFocusSnapshot::default()
        };
        let packed = snap.pack();
        assert_eq!(packed, (u32::from(r) << RACK_SHIFT) & RACK_MASK);
        assert_eq!(RtFocusSnapshot::unpack(packed), snap);
    }
    for t in 0..=15u8 {
        let snap = RtFocusSnapshot {
            selected_track: TrackId::clamped(t),
            ..RtFocusSnapshot::default()
        };
        let packed = snap.pack();
        assert_eq!(packed, (u32::from(t) << TRACK_SHIFT) & TRACK_MASK);
        assert_eq!(RtFocusSnapshot::unpack(packed), snap);
    }
    for &mode in &all_modes {
        let snap = RtFocusSnapshot {
            pad_mode: mode,
            ..RtFocusSnapshot::default()
        };
        let packed = snap.pack();
        assert_eq!(
            packed,
            (u32::from(mode.as_u8()) << PAD_MODE_SHIFT) & PAD_MODE_MASK
        );
        assert_eq!(RtFocusSnapshot::unpack(packed), snap);
    }
    for &layer in &all_layers {
        let snap = RtFocusSnapshot {
            rack_layer: layer,
            ..RtFocusSnapshot::default()
        };
        let packed = snap.pack();
        assert_eq!(
            packed,
            (u32::from(layer.as_u8()) << RACK_LAYER_SHIFT) & RACK_LAYER_MASK
        );
        assert_eq!(RtFocusSnapshot::unpack(packed), snap);
    }

    let cap_snap = RtFocusSnapshot {
        pads_captured: true,
        ..RtFocusSnapshot::default()
    };
    assert_eq!(cap_snap.pack(), PADS_CAPTURED_BIT);
    assert_eq!(RtFocusSnapshot::unpack(PADS_CAPTURED_BIT), cap_snap);

    let sil_snap = RtFocusSnapshot {
        pads_silent: true,
        ..RtFocusSnapshot::default()
    };
    assert_eq!(sil_snap.pack(), PADS_SILENT_BIT);
    assert_eq!(RtFocusSnapshot::unpack(PADS_SILENT_BIT), sil_snap);

    for epoch in [0u32, 1, 0x0001_5555, 0x0000_AAAA, EPOCH_MAX] {
        let snap = RtFocusSnapshot {
            epoch,
            ..RtFocusSnapshot::default()
        };
        let packed = snap.pack();
        assert_eq!(packed, (epoch << EPOCH_SHIFT) & EPOCH_MASK);
        assert_eq!(RtFocusSnapshot::unpack(packed), snap);
    }

    // Verify all 32 single-bit patterns round-trip cleanly.
    for bit in 0..32u32 {
        let word = 1u32 << bit;
        let unpacked = RtFocusSnapshot::unpack(word);
        assert_eq!(unpacked.pack(), word);
    }

    // Verify FocusContext default, masking of oversized epoch, and RtFocusWord API.
    let def = FocusContext::default();
    assert_eq!(def, FocusContext::new_default());
    assert_eq!(def.pack_rt(), 0);
    assert_eq!(
        def.selected_fx_slot,
        FxSlotTarget::Track {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: FxSlotId::ZERO,
        }
    );

    let ctx = FocusContext {
        focused_rack: RackId::from_const(14),
        selected_track: TrackId::from_const(6),
        selected_pattern: PatternId::from_const(9),
        selected_fx_slot: FxSlotTarget::RackBus {
            rack: RackId::from_const(14),
            slot: FxSlotId::from_const(1),
        },
        pad_mode: PadMode::RackSelect,
        rack_layer: RackLayer::Fx,
        pads_captured: true,
        pads_silent: false,
        epoch: u32::MAX, // upper bits masked to EPOCH_MAX
    };
    assert_eq!(ctx.to_rt_snapshot().epoch, EPOCH_MAX);

    let word = RtFocusWord::new(RtFocusSnapshot::default());
    assert_eq!(word.raw(), 0);
    word.store(&ctx);
    assert_eq!(word.raw(), ctx.pack_rt());
    assert_eq!(word.load().epoch, EPOCH_MAX);

    // publish_next_epoch wraps EPOCH_MAX -> 0 -> 1 -> 2 and copies fields from ctx.
    let s0 = word.publish_next_epoch(&ctx);
    assert_eq!(s0.epoch, 0);
    assert_eq!(s0.focused_rack.get(), 14);
    assert_eq!(s0.selected_track.get(), 6);
    assert_eq!(s0.pad_mode, PadMode::RackSelect);
    assert_eq!(s0.rack_layer, RackLayer::Fx);
    assert!(s0.pads_captured);
    assert!(!s0.pads_silent);
    assert_eq!(word.load(), s0);

    let s1 = word.publish_next_epoch(&ctx);
    assert_eq!(s1.epoch, 1);
    assert_eq!(word.raw(), s1.pack());

    // store_snapshot replaces entire atomic word.
    let custom_snap = RtFocusSnapshot {
        focused_rack: RackId::from_const(3),
        selected_track: TrackId::from_const(12),
        pad_mode: PadMode::Mute,
        rack_layer: RackLayer::Synth,
        pads_captured: false,
        pads_silent: true,
        epoch: EPOCH_MAX - 1,
    };
    word.store_snapshot(custom_snap);
    assert_eq!(word.load(), custom_snap);
    assert_eq!(word.raw(), custom_snap.pack());

    let s_max = word.publish_next_epoch(&def);
    assert_eq!(s_max.epoch, EPOCH_MAX);
    assert_eq!(s_max.focused_rack.get(), 0);
}

// ---------------------------------------------------------------------------
// 4. Hardware Bounds (`hardware.rs`)
// ---------------------------------------------------------------------------

#[test]
fn hardware_led_dimmer_dac7811_and_lamp_frame_bounds() {
    assert_eq!(SPI_LED_RGB_MAX, 74);
    assert_eq!(SPI_DIMMER_MIN, 1);
    assert_eq!(SPI_DIMMER_MAX, 4);
    assert_eq!(DAC7811_MIN_CODE, 4);
    assert_eq!(DAC7811_MAX_CODE, 3276);
    assert_eq!(DAC7811_CTRL_LOAD, 0x1000);

    // LedLevel
    assert_eq!(LedLevel::OFF.get(), 0);
    assert_eq!(LedLevel::MAX.get(), 74);
    assert_eq!(LedLevel::default(), LedLevel::OFF);
    assert_eq!(LedLevel::new(0).map(LedLevel::get), Some(0));
    assert_eq!(LedLevel::new(37).map(LedLevel::get), Some(37));
    assert_eq!(LedLevel::new(74).map(LedLevel::get), Some(74));
    assert_eq!(LedLevel::new(75), None);
    assert_eq!(LedLevel::new(255), None);
    assert_eq!(LedLevel::clamped(0).get(), 0);
    assert_eq!(LedLevel::clamped(73).get(), 73);
    assert_eq!(LedLevel::clamped(74).get(), 74);
    assert_eq!(LedLevel::clamped(75).get(), 74);
    assert_eq!(LedLevel::clamped(255).get(), 74);

    // DimLevel
    assert_eq!(DimLevel::MIN.get(), 1);
    assert_eq!(DimLevel::MAX.get(), 4);
    assert_eq!(DimLevel::default(), DimLevel::MAX);
    assert_eq!(DimLevel::new(0), None);
    for v in 1..=4u8 {
        assert_eq!(DimLevel::new(v).map(DimLevel::get), Some(v));
        assert_eq!(DimLevel::clamped(v).get(), v);
    }
    assert_eq!(DimLevel::new(5), None);
    assert_eq!(DimLevel::clamped(0).get(), 1);
    assert_eq!(DimLevel::clamped(5).get(), 4);
    assert_eq!(DimLevel::clamped(255).get(), 4);

    // Dac7811Code
    assert_eq!(Dac7811Code::MIN.get(), 4);
    assert_eq!(Dac7811Code::MAX.get(), 3276);
    assert_eq!(Dac7811Code::default(), Dac7811Code::MIN);
    assert_eq!(Dac7811Code::new(0), None);
    assert_eq!(Dac7811Code::new(3), None);
    assert_eq!(Dac7811Code::new(4).map(Dac7811Code::get), Some(4));
    assert_eq!(Dac7811Code::new(1000).map(Dac7811Code::get), Some(1000));
    assert_eq!(Dac7811Code::new(3276).map(Dac7811Code::get), Some(3276));
    assert_eq!(Dac7811Code::new(3277), None);
    assert_eq!(Dac7811Code::clamped(0).get(), 4);
    assert_eq!(Dac7811Code::clamped(3).get(), 4);
    assert_eq!(Dac7811Code::clamped(4).get(), 4);
    assert_eq!(Dac7811Code::clamped(0x0234).get(), 0x0234);
    assert_eq!(Dac7811Code::clamped(3276).get(), 3276);
    assert_eq!(Dac7811Code::clamped(3277).get(), 3276);
    assert_eq!(Dac7811Code::clamped(0).to_be_wire(), [0x10, 0x04]);
    assert_eq!(Dac7811Code::clamped(0x0234).to_be_wire(), [0x12, 0x34]);
    assert_eq!(Dac7811Code::clamped(4095).to_be_wire(), [0x1C, 0xCC]);

    // LampFrame::clamp_in_place across ALL 32 RGB entries (16 pads + 16 steps) & dimmer edges
    let mut frame = LampFrame::default();
    assert_eq!(frame, LampFrame::new());
    assert_eq!(frame.dimmer, SPI_DIMMER_MAX);
    frame.button_leds = 0xA55A;
    frame.hard_mute = true;
    frame.standby_req = true;

    for i in 0..16usize {
        frame.pads_rgb[i] = [74 + (i as u8), (i as u8) * 5, 255 - (i as u8)];
        frame.step_rgb[i] = [200 - (i as u8), 75 + (i as u8), (i as u8) * 4];
    }
    frame.dimmer = 0;
    frame.clamp_in_place();

    assert_eq!(frame.dimmer, 1);
    assert_eq!(frame.button_leds, 0xA55A);
    assert!(frame.hard_mute);
    assert!(frame.standby_req);
    for i in 0..16usize {
        assert_eq!(frame.pads_rgb[i], [74, ((i as u8) * 5).min(74), 74]);
        assert_eq!(frame.step_rgb[i], [74, 74, (i as u8) * 4]);
    }

    frame.dimmer = 3;
    frame.clamp_in_place();
    assert_eq!(frame.dimmer, 3);

    frame.dimmer = 5;
    frame.clamp_in_place();
    assert_eq!(frame.dimmer, 4);
}

// ---------------------------------------------------------------------------
// 5. Surface & InputRouter (`surface.rs`)
// ---------------------------------------------------------------------------

#[test]
fn surface_gesture_rules_and_input_router_cover_every_rule_and_guard() {
    assert!(validate_gesture_rules(GESTURE_RULES));
    assert!(validate_no_home_timers(GESTURE_RULES));
    assert!(validate_gesture_rules(&[]));
    assert!(validate_no_home_timers(&[]));

    // Non-HomeBtn DoubleTap & LongPressMs are allowed by both validators.
    let ok_non_home = [
        GestureRule {
            control: ControlId::SaveBtn,
            trigger: GestureTrigger::DoubleTap,
            modifier_mask: modifier::SHIFT,
            required_mode: None,
            action: SurfaceAction::SaveProject,
            priority: 10,
        },
        GestureRule {
            control: ControlId::PowerKey,
            trigger: GestureTrigger::LongPressMs(POWER_SHEET_HOLD_MS),
            modifier_mask: modifier::NONE,
            required_mode: None,
            action: SurfaceAction::RequestPowerSheet,
            priority: 100,
        },
    ];
    assert!(validate_gesture_rules(&ok_non_home));
    assert!(validate_no_home_timers(&ok_non_home));

    // Multi-modifier rule rejected by validate_gesture_rules.
    let multi_mod = [GestureRule {
        control: ControlId::UndoBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT | modifier::COPY,
        required_mode: None,
        action: SurfaceAction::Undo,
        priority: 1,
    }];
    assert!(!validate_gesture_rules(&multi_mod));
    assert!(validate_no_home_timers(&multi_mod));

    // HomeBtn timers rejected by both validators.
    for bad_trigger in [GestureTrigger::DoubleTap, GestureTrigger::LongPressMs(1)] {
        let bad = [GestureRule {
            control: ControlId::HomeBtn,
            trigger: bad_trigger,
            modifier_mask: modifier::NONE,
            required_mode: None,
            action: SurfaceAction::OpenScreen(ScreenId::Utility),
            priority: 1,
        }];
        assert!(!validate_no_home_timers(&bad));
        assert!(!validate_gesture_rules(&bad));
    }

    let router = InputRouter::default();
    let mode = PadMode::TrackTrigger;

    // Every canonical rule in GESTURE_RULES resolves to its declared action.
    for rule in GESTURE_RULES {
        let resolved = router.resolve(rule.control, rule.trigger, rule.modifier_mask, mode);
        assert_eq!(resolved, Some(rule.action));
    }

    // Spot-check controls not previously asserted individually in unit tests.
    assert_eq!(
        router.resolve(
            ControlId::TransportPlay,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::TransportRestart)
    );
    assert_eq!(
        router.resolve(
            ControlId::TransportRec,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::MotionRecordArmToggle)
    );
    assert_eq!(
        router.resolve(
            ControlId::StripModeBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::CycleStripMode)
    );
    assert_eq!(
        router.resolve(
            ControlId::StripModeBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::OpenStripAssignSheet)
    );
    assert_eq!(
        router.resolve(
            ControlId::StripHoldBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::ToggleStripHold)
    );
    assert_eq!(
        router.resolve(
            ControlId::StripHoldBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::ResetStripHold)
    );
    assert_eq!(
        router.resolve(
            ControlId::AfsActiveBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::ToggleAfsActive)
    );
    assert_eq!(
        router.resolve(
            ControlId::AfsActiveBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::OpenAfsRoutingSheet)
    );
    assert_eq!(
        router.resolve(
            ControlId::UsbStopBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::UsbRescan)
    );
    assert_eq!(
        router.resolve(
            ControlId::UndoBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::Undo)
    );
    assert_eq!(
        router.resolve(
            ControlId::UndoBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        Some(SurfaceAction::Redo)
    );
    assert_eq!(
        router.resolve(
            ControlId::RedoBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::Redo)
    );
    assert_eq!(
        router.resolve(
            ControlId::SaveBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::SaveProject)
    );
    assert_eq!(
        router.resolve(
            ControlId::EncoderTap(6),
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode
        ),
        None
    );

    // Multi-modifier rejection across all pairs.
    assert_eq!(
        router.resolve(
            ControlId::SaveBtn,
            GestureTrigger::Tap,
            modifier::SHIFT | modifier::FUNC,
            mode
        ),
        None
    );
    assert_eq!(
        router.resolve(ControlId::HomeBtn, GestureTrigger::Tap, u16::MAX, mode),
        None
    );

    // PowerKey threshold boundary (< 1500 vs >= 1500).
    assert_eq!(
        router.resolve(
            ControlId::PowerKey,
            GestureTrigger::LongPressMs(POWER_SHEET_HOLD_MS - 1),
            modifier::NONE,
            mode
        ),
        None
    );
    assert_eq!(
        router.resolve(
            ControlId::PowerKey,
            GestureTrigger::LongPressMs(POWER_SHEET_HOLD_MS),
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::RequestPowerSheet)
    );
    assert_eq!(
        router.resolve(
            ControlId::PowerKey,
            GestureTrigger::LongPressMs(POWER_SHEET_HOLD_MS + 500),
            modifier::NONE,
            mode
        ),
        Some(SurfaceAction::RequestPowerSheet)
    );

    // update_power_key & reset_power_key
    let mut r = InputRouter::new();
    assert_eq!(r.power_held_ms(), 0);
    assert!(!r.power_sheet_emitted());
    assert_eq!(r.update_power_key(true, 1499), None);
    assert_eq!(r.power_held_ms(), 1499);
    assert!(!r.power_sheet_emitted());
    assert_eq!(
        r.update_power_key(true, 1),
        Some(SurfaceAction::RequestPowerSheet)
    );
    assert_eq!(r.power_held_ms(), 1500);
    assert!(r.power_sheet_emitted());
    assert_eq!(r.update_power_key(true, 100), None);
    assert_eq!(r.power_held_ms(), 1600);

    r.reset_power_key();
    assert_eq!(r.power_held_ms(), 0);
    assert!(!r.power_sheet_emitted());
    assert_eq!(
        r.update_power_key(true, 1500),
        Some(SurfaceAction::RequestPowerSheet)
    );
}

// ---------------------------------------------------------------------------
// 6. Touchscreen Calibration & DSX1128 Debouncer (`touch.rs`)
// ---------------------------------------------------------------------------

#[test]
fn touch_calibration_recovers_general_rotated_affine_and_rejects_bad_inputs() {
    assert_eq!(SCREEN_WIDTH, 800);
    assert_eq!(SCREEN_HEIGHT, 480);
    assert_eq!(SCREEN_MAX_X, 799);
    assert_eq!(SCREEN_MAX_Y, 479);
    assert_eq!(RAW_TOUCH_MAX, 1023);
    assert_eq!(RAW_IDLE_THRESHOLD, 20);
    assert_eq!(DEBOUNCE_SAMPLES, 4);
    assert_eq!(JUMP_MAX, 48);

    // TouchPoint clamping & rounding boundaries.
    assert_eq!(
        TouchPoint::new_clamped(799, 479),
        TouchPoint { x: 799, y: 479 }
    );
    assert_eq!(
        TouchPoint::new_clamped(800, 480),
        TouchPoint { x: 799, y: 479 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(0.0, 0.0),
        TouchPoint { x: 0, y: 0 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(0.4, 0.4),
        TouchPoint { x: 0, y: 0 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(0.6, 0.6),
        TouchPoint { x: 1, y: 1 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(799.0, 479.0),
        TouchPoint { x: 799, y: 479 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(f32::NEG_INFINITY, f32::NAN),
        TouchPoint { x: 0, y: 0 }
    );

    // RawTouchSample idle/active/range/clamp boundaries.
    assert!(RawTouchSample::IDLE.is_idle());
    assert!(!RawTouchSample::IDLE.is_active());
    assert!(RawTouchSample { x: 20, y: 20 }.is_idle());
    assert!(RawTouchSample { x: 21, y: 0 }.is_active());
    assert!(RawTouchSample { x: 0, y: 21 }.is_active());
    assert!(RawTouchSample { x: 1023, y: 1023 }.is_in_range());
    assert!(!RawTouchSample { x: 1024, y: 1023 }.is_in_range());
    assert!(!RawTouchSample { x: 1023, y: 1024 }.is_in_range());
    assert_eq!(
        RawTouchSample { x: 1500, y: 2000 }.clamped(),
        RawTouchSample { x: 1023, y: 1023 }
    );

    // Factory default & matrix/determinant.
    let factory = TouchCalibration::default();
    assert_eq!(factory, TouchCalibration::factory_default());
    let fm = factory.matrix();
    assert!(fm[0] < 0.0);
    assert_eq!(fm[1], 0.0);
    assert_eq!(fm[3], 0.0);
    assert!(fm[4] > 0.0);
    assert!(factory.determinant().abs() >= MIN_CAL_DET);
    assert_eq!(
        factory.map(RawTouchSample::new(940, 87)),
        TouchPoint { x: 40, y: 29 }
    );
    assert_eq!(
        factory.map(RawTouchSample::new(72, 866)),
        TouchPoint { x: 760, y: 434 }
    );

    // from_matrix validation: off-diagonal det, non-finite in every slot, singular.
    let skewed = TouchCalibration::from_matrix([0.0, 0.5, 10.0, -0.5, 0.0, 20.0]);
    assert!(skewed.is_ok());
    if let Ok(cal) = skewed {
        assert!((cal.determinant() - 0.25).abs() < 1e-6);
    }
    for bad_idx in 0..6usize {
        let mut m = [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0];
        m[bad_idx] = f32::NAN;
        assert_eq!(
            TouchCalibration::from_matrix(m),
            Err(TouchCalError::NonFiniteInput)
        );
        m[bad_idx] = f32::INFINITY;
        assert_eq!(
            TouchCalibration::from_matrix(m),
            Err(TouchCalError::NonFiniteInput)
        );
    }
    assert!(TouchCalibration::from_matrix([2e-3, 0.0, 0.0, 0.0, 1e-3, 0.0]).is_ok());
    assert!(TouchCalibration::from_matrix([-2e-3, 0.0, 0.0, 0.0, 1e-3, 0.0]).is_ok());
    assert_eq!(
        TouchCalibration::from_matrix([5e-4, 0.0, 0.0, 0.0, 1e-3, 0.0]),
        Err(TouchCalError::SingularMatrix)
    );
    // Overflowing determinant (finite inputs whose product overflows to Inf) -> SingularMatrix.
    assert_eq!(
        TouchCalibration::from_matrix([f32::MAX, 0.0, 0.0, 0.0, f32::MAX, 0.0]),
        Err(TouchCalError::SingularMatrix)
    );

    // Exact recovery of a general affine with non-zero rotation/skew (all 6 coefficients non-zero).
    let true_m: [f32; 6] = [-0.75, 0.08, 720.0, -0.05, 0.52, 30.0];
    let raw_pts = [
        RawTouchSample::new(900, 100),
        RawTouchSample::new(100, 120),
        RawTouchSample::new(120, 860),
        RawTouchSample::new(880, 840),
        RawTouchSample::new(500, 480),
    ];
    let mut targets = [(0.0f32, 0.0f32); 5];
    for i in 0..5 {
        let rx = raw_pts[i].x as f32;
        let ry = raw_pts[i].y as f32;
        targets[i] = (
            true_m[0] * rx + true_m[1] * ry + true_m[2],
            true_m[3] * rx + true_m[4] * ry + true_m[5],
        );
    }
    let solved = TouchCalibration::solve_5_point(targets, raw_pts);
    assert!(solved.is_ok());
    if let Ok(cal) = solved {
        let m = cal.matrix();
        for i in 0..6 {
            assert!((m[i] - true_m[i]).abs() < 1e-3);
        }
        // Check corner clamping to [0..=799] x [0..=479].
        let c0 = cal.map(RawTouchSample::new(0, 0));
        let c1 = cal.map(RawTouchSample::new(1023, 1023));
        assert!(c0.x <= SCREEN_MAX_X && c0.y <= SCREEN_MAX_Y);
        assert!(c1.x <= SCREEN_MAX_X && c1.y <= SCREEN_MAX_Y);
    }

    // RawOutOfRange rejection (raw struct constructed directly with > 1023).
    let mut oob_raw = raw_pts;
    oob_raw[1] = RawTouchSample { x: 1024, y: 120 };
    assert_eq!(
        TouchCalibration::solve_5_point(targets, oob_raw),
        Err(TouchCalError::RawOutOfRange)
    );

    // NonFiniteInput in target Y coordinate.
    let mut nan_y_targets = targets;
    nan_y_targets[4].1 = f32::INFINITY;
    assert_eq!(
        TouchCalibration::solve_5_point(nan_y_targets, raw_pts),
        Err(TouchCalError::NonFiniteInput)
    );

    // Exact MIN_CAL_RAW_SPAN boundary: 199 fails (in X or Y), 200 succeeds!
    let span_x_199 = [
        RawTouchSample::new(300, 100),
        RawTouchSample::new(300 + MIN_CAL_RAW_SPAN - 1, 100),
        RawTouchSample::new(300 + MIN_CAL_RAW_SPAN - 1, 600),
        RawTouchSample::new(300, 600),
        RawTouchSample::new(400, 350),
    ];
    assert_eq!(
        TouchCalibration::solve_5_point(targets, span_x_199),
        Err(TouchCalError::InsufficientRawSpan)
    );
    let span_y_199 = [
        RawTouchSample::new(100, 300),
        RawTouchSample::new(600, 300),
        RawTouchSample::new(600, 300 + MIN_CAL_RAW_SPAN - 1),
        RawTouchSample::new(100, 300 + MIN_CAL_RAW_SPAN - 1),
        RawTouchSample::new(350, 400),
    ];
    assert_eq!(
        TouchCalibration::solve_5_point(targets, span_y_199),
        Err(TouchCalError::InsufficientRawSpan)
    );
    let span_exact_200 = [
        RawTouchSample::new(300, 300),
        RawTouchSample::new(300 + MIN_CAL_RAW_SPAN, 300),
        RawTouchSample::new(300 + MIN_CAL_RAW_SPAN, 300 + MIN_CAL_RAW_SPAN),
        RawTouchSample::new(300, 300 + MIN_CAL_RAW_SPAN),
        RawTouchSample::new(400, 400),
    ];
    assert!(TouchCalibration::solve_5_point(targets, span_exact_200).is_ok());

    // Collinear targets with non-collinear raw points -> SingularMatrix via from_matrix.
    let flat_targets = [(100.0, 100.0); 5];
    assert_eq!(
        TouchCalibration::solve_5_point(flat_targets, raw_pts),
        Err(TouchCalError::SingularMatrix)
    );
}

#[test]
fn dsx1128_debouncer_exact_window_jump_boundary_and_release() {
    let cal = TouchCalibration::factory_default();
    let mut db = Dsx1128Debouncer::new(cal);
    assert_eq!(db.calibration(), cal);
    assert!(!db.is_pressed());
    assert_eq!(db.last_point(), None);

    // Pre-press jump resets steady_count to 1 (not 0), so 3 more steady samples emit Down.
    assert_eq!(db.process(RawTouchSample::new(500, 500)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(500, 500)), TouchEvent::None);
    // Jump of +49 in X (> JUMP_MAX=48) restarts streak at count = 1.
    assert_eq!(db.process(RawTouchSample::new(549, 500)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(549, 500)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(549, 500)), TouchEvent::None);
    assert!(!db.is_pressed());
    // 4th sample at (549, 500) emits Down!
    let ev_down = db.process(RawTouchSample::new(549, 500));
    assert!(matches!(ev_down, TouchEvent::Down(_)));
    assert!(db.is_pressed());
    assert!(db.last_point().is_some());

    // Exact JUMP_MAX (48) in X and in Y is ACCEPTED while pressed.
    assert!(matches!(
        db.process(RawTouchSample::new(549 + JUMP_MAX, 500)),
        TouchEvent::Move(_)
    ));
    assert!(matches!(
        db.process(RawTouchSample::new(549 + JUMP_MAX, 500 + JUMP_MAX)),
        TouchEvent::Move(_)
    ));

    // JUMP_MAX + 1 (49) in X or Y is REJECTED while pressed without changing last_point.
    let saved_pt = db.last_point();
    assert_eq!(
        db.process(RawTouchSample::new(549 + JUMP_MAX + 49, 500 + JUMP_MAX)),
        TouchEvent::None
    );
    assert_eq!(
        db.process(RawTouchSample::new(549 + JUMP_MAX, 500 + JUMP_MAX + 49)),
        TouchEvent::None
    );
    assert_eq!(db.last_point(), saved_pt);

    // Out-of-range raw sample acts as idle/release sample (4 consecutive emit Up).
    let oob = RawTouchSample { x: 1024, y: 500 };
    assert_eq!(db.process(oob), TouchEvent::None);
    assert_eq!(db.process(oob), TouchEvent::None);
    assert_eq!(db.process(oob), TouchEvent::None);
    assert!(db.is_pressed());
    assert_eq!(db.process(oob), TouchEvent::Up);
    assert!(!db.is_pressed());
    assert_eq!(db.last_point(), None);

    // Idle sample before 4 active samples resets streak to 0.
    assert_eq!(db.process(RawTouchSample::new(400, 400)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(400, 400)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::IDLE), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(400, 400)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(400, 400)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(400, 400)), TouchEvent::None);
    assert!(!db.is_pressed());
    assert!(matches!(
        db.process(RawTouchSample::new(400, 400)),
        TouchEvent::Down(_)
    ));

    // set_calibration & reset.
    if let Ok(alt_cal) = TouchCalibration::from_matrix([0.5, 0.0, 10.0, 0.0, 0.5, 10.0]) {
        db.set_calibration(alt_cal);
        assert_eq!(db.calibration(), alt_cal);
    }
    db.reset();
    assert!(!db.is_pressed());
    assert_eq!(db.last_point(), None);
}

// ---------------------------------------------------------------------------
// 7. Panel SPI Framing & PowerKeyDebouncer (`panel.rs`)
// ---------------------------------------------------------------------------

#[test]
fn panel_tx_rx_crc_swab32_and_power_independence_invariants() {
    assert_eq!(PANEL_FRAME_LEN, 128);
    assert_eq!(PANEL_FRAME_WORDS, 32);
    assert_eq!(PANEL_CRC_LEN, 124);
    assert_eq!(PANEL_LED_COUNT, 96);
    assert_eq!(PANEL_TICK_MS, 3);
    assert_eq!(POWER_DEBOUNCE_FRAMES, 17);

    // CRC-16/X-25 vectors
    assert_eq!(crc16_x25(&[]), 0x0000);
    assert_eq!(crc16_x25(b"123456789"), 0x906E);
    assert_ne!(crc16_x25(b"123456788"), 0x906E);

    // TX_HARD_MUTE_FRAME and PanelTxFrame::default()
    let def_tx = PanelTxFrame::default();
    assert_eq!(def_tx, PanelTxFrame::new_hard_mute());
    assert_eq!(def_tx.seal(), TX_HARD_MUTE_FRAME);
    assert_eq!(def_tx.seal_swab32(), TX_HARD_MUTE_FRAME_SWAB32);
    assert_eq!(TX_HARD_MUTE_FRAME[0], PANEL_TX_HEADER);
    assert_eq!(TX_HARD_MUTE_FRAME[PANEL_TX_HARD_MUTE_IDX], 1);
    assert_eq!(TX_HARD_MUTE_FRAME[PANEL_TX_STANDBY_ACK_IDX], 0);
    assert_eq!(TX_HARD_MUTE_FRAME[PANEL_TX_HEARTBEAT_IDX], 0);
    assert_eq!(TX_HARD_MUTE_FRAME[PANEL_TX_DIMMER_IDX], SPI_DIMMER_MIN);
    assert_eq!(TX_HARD_MUTE_FRAME[PANEL_TX_SYNC_IDX], PANEL_TX_SYNC_MARKER);
    assert_eq!(unswab32_rx(&TX_HARD_MUTE_FRAME_SWAB32), TX_HARD_MUTE_FRAME);

    // PanelTxFrame setters & LampFrame conversion
    let mut lamp = LampFrame::new();
    for i in 0..16usize {
        lamp.step_rgb[i] = [(i as u8) * 6, 80, 74];
        lamp.pads_rgb[i] = [100, (i as u8) * 3, 255];
    }
    lamp.button_leds = 0x1234;
    lamp.dimmer = 2;
    lamp.hard_mute = false;
    lamp.standby_req = true;

    let mut tx = PanelTxFrame::from_lamp_frame(&lamp);
    // Legacy button_leds 0x1234 maps little-endian into mono bytes TX[97..=98]
    // before set_mono_leds overwrites the full 5-byte monochrome field.
    assert_eq!(tx.mono_leds(), [0x34, 0x12, 0, 0, 0]);
    tx.set_mono_leds([0x11, 0x22, 0x33, 0x44, 0x55]);
    assert!(tx.set_led(95, LedLevel::clamped(50)));
    assert!(!tx.set_led(96, LedLevel::MAX));

    let sealed = tx.seal();
    assert_eq!(sealed[0], PANEL_TX_HEADER);
    // Verified SP-16 M1 IC8005 SSOT: step_rgb[0..16] -> TX[1..=48], pads_rgb[0..16] -> TX[49..=96]
    // step_rgb[0] -> TX[1..=3] ([0, 80, 74] clamped to [0, 74, 74])
    assert_eq!(sealed[1], 0);
    assert_eq!(sealed[2], 74);
    assert_eq!(sealed[3], 74);
    // step_rgb[1] -> TX[4..=6] ([6, 80, 74] clamped to [6, 74, 74])
    assert_eq!(sealed[4], 6);
    assert_eq!(sealed[5], 74);
    assert_eq!(sealed[6], 74);
    // pads_rgb[0] -> TX[49..=51] ([100, 0, 255] clamped to [74, 0, 74])
    assert_eq!(sealed[49], 74);
    assert_eq!(sealed[50], 0);
    assert_eq!(sealed[51], 74);
    // pads_rgb[1] -> TX[52..=54] ([100, 3, 255] clamped to [74, 3, 74])
    assert_eq!(sealed[52], 74);
    assert_eq!(sealed[53], 3);
    assert_eq!(sealed[54], 74);
    // set_led(95, 50) -> TX[96]
    assert_eq!(sealed[96], 50);
    // mono LEDs TX[97..=101]
    assert_eq!(&sealed[97..=101], &[0x11, 0x22, 0x33, 0x44, 0x55]);
    assert_eq!(sealed[PANEL_TX_HARD_MUTE_IDX], 0);
    assert_eq!(sealed[PANEL_TX_STANDBY_ACK_IDX], 1);
    assert_eq!(sealed[PANEL_TX_DIMMER_IDX], 2);
    assert_eq!(sealed[PANEL_TX_SYNC_IDX], PANEL_TX_SYNC_MARKER);
    assert_eq!(
        u16::from_le_bytes([sealed[124], sealed[125]]),
        crc16_x25(&sealed[..PANEL_CRC_LEN])
    );
    assert_eq!(unswab32_rx(&tx.seal_swab32()), sealed);

    // PanelRxFrame: test all 4 combinations of (RX[5] bit 4) x (RX[62] HardMute echo)
    for power_pressed in [false, true] {
        for hard_mute_echo in [false, true] {
            let raw = build_valid_rx_frame(power_pressed, hard_mute_echo);
            let words = swab32_bytes(&raw);
            let parsed = PanelRxFrame::parse_swab32(&words);
            assert!(parsed.is_ok());
            if let Ok(rx) = parsed {
                assert_eq!(rx.power_pressed(), power_pressed);
                assert_eq!(rx.hard_mute_echo(), hard_mute_echo);
                assert_eq!(rx.raw_bytes(), &raw);
            }
        }
    }

    // PanelRxFrame: verify buttons, pad_pressures (all 16), pad_contacts (all 16),
    // pots (all 3), encoders (all 7), and raw_touch (out-of-range preserved unclamped).
    let mut rich = build_valid_rx_frame(true, false);
    rich[1..=5].copy_from_slice(&[0xA1, 0xB2, 0xC3, 0xD4, !0x10u8]);
    for i in 0..16usize {
        let p_off = 0x06 + i * 2;
        rich[p_off..=p_off + 1].copy_from_slice(&((100 + i * 50) as u16).to_be_bytes());
        let c_off = 0x3F + i * 2;
        rich[c_off..=c_off + 1].copy_from_slice(&((200 + i * 30) as u16).to_be_bytes());
    }
    rich[0x26..=0x27].copy_from_slice(&111u16.to_be_bytes());
    rich[0x28..=0x29].copy_from_slice(&555u16.to_be_bytes());
    rich[0x2A..=0x2B].copy_from_slice(&999u16.to_be_bytes());
    rich[0x2C..=0x2D].copy_from_slice(&2000u16.to_be_bytes()); // preserved unclamped
    rich[0x2E..=0x2F].copy_from_slice(&456u16.to_be_bytes());
    let encs = [-120i16, -1, 0, 1, 25, -300, 1024];
    for (i, &val) in encs.iter().enumerate() {
        let off = 0x30 + i * 2;
        rich[off..=off + 1].copy_from_slice(&val.to_be_bytes());
    }
    seal_rx_crc(&mut rich);

    let parsed = PanelRxFrame::parse(&rich);
    assert!(parsed.is_ok());
    if let Ok(rx) = parsed {
        assert_eq!(rx.buttons(), [0xA1, 0xB2, 0xC3, 0xD4, !0x10u8]);
        assert!(rx.power_pressed());
        assert!(!rx.hard_mute_echo());
        let raw_touch = rx.raw_touch();
        assert_eq!(raw_touch, RawTouchSample::from_raw_unclamped(2000, 456));
        assert!(!raw_touch.is_in_range());
        assert_eq!(rx.pots(), [111, 555, 999]);
        assert_eq!(rx.encoders(), encs);
        let pressures = rx.pad_pressures();
        let contacts = rx.pad_contacts();
        for i in 0..16usize {
            assert_eq!(pressures[i], (100 + i * 50) as u16);
            assert_eq!(contacts[i], (200 + i * 30) as u16);
        }
    }

    // Invalid header & CRC mismatch exact error fields.
    let mut bad_hdr = rich;
    bad_hdr[0] = 0x02;
    assert_eq!(
        PanelRxFrame::parse(&bad_hdr),
        Err(PanelRxError::InvalidHeader { found: 0x02 })
    );

    let mut bad_crc = rich;
    let orig_crc = u16::from_le_bytes([bad_crc[124], bad_crc[125]]);
    bad_crc[124] ^= 0xFF;
    let corrupted_crc = u16::from_le_bytes([bad_crc[124], bad_crc[125]]);
    assert_eq!(
        PanelRxFrame::parse(&bad_crc),
        Err(PanelRxError::CrcMismatch {
            expected: orig_crc,
            actual: corrupted_crc,
        })
    );
}

#[test]
fn power_key_debouncer_handles_invalid_frames_early_release_and_large_tick(
) -> Result<(), PanelRxError> {
    let pressed_raw = build_valid_rx_frame(true, false);
    let idle_raw = build_valid_rx_frame(false, true);
    let p_frame = PanelRxFrame::parse(&pressed_raw)?;
    let i_frame = PanelRxFrame::parse(&idle_raw)?;

    let mut db = PowerKeyDebouncer::default();
    assert!(!db.idle_observed());
    assert!(!db.is_debounced_pressed());
    assert_eq!(db.consecutive_frames(), 0);
    assert_eq!(db.held_ms(), 0);
    assert!(!db.power_sheet_triggered());

    // Pressed before idle -> ignored.
    assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
    assert!(!db.idle_observed());

    // Idle observed.
    assert_eq!(db.update_3ms(&i_frame), PowerKeyEvent::None);
    assert!(db.idle_observed());

    // Invalid frame before 17-frame debounce resets unconfirmed streak.
    for _ in 0..10 {
        assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
    }
    assert_eq!(db.consecutive_frames(), 10);
    assert_eq!(db.held_ms(), 30);
    db.on_invalid_frame();
    assert_eq!(db.consecutive_frames(), 0);
    assert_eq!(db.held_ms(), 0);

    // Release before debounce emits None (not Released).
    for _ in 0..5 {
        assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
    }
    assert_eq!(db.update_3ms(&i_frame), PowerKeyEvent::None);
    assert_eq!(db.consecutive_frames(), 0);

    // Confirm debounced press at frame 17, then verify on_invalid_frame does NOT drop it.
    for _ in 0..16 {
        assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
    }
    assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::DebouncedPress);
    assert!(db.is_debounced_pressed());
    db.on_invalid_frame();
    assert!(db.is_debounced_pressed());
    assert_eq!(db.consecutive_frames(), 17);
    assert_eq!(db.held_ms(), 51);

    // Release emits Released.
    assert_eq!(db.update_3ms(&i_frame), PowerKeyEvent::Released);
    assert!(!db.is_debounced_pressed());

    // Large tick_ms (100 ms/frame): frame 17 reaches 1700 ms >= 1500 ms -> directly PowerSheetRequested.
    for _ in 0..16 {
        assert_eq!(db.update(&p_frame, 100), PowerKeyEvent::None);
    }
    assert_eq!(db.update(&p_frame, 100), PowerKeyEvent::PowerSheetRequested);
    assert!(db.is_debounced_pressed());
    assert!(db.power_sheet_triggered());
    assert_eq!(db.held_ms(), 1700);
    // Subsequent frames while still held emit None.
    assert_eq!(db.update(&p_frame, 100), PowerKeyEvent::None);
    assert_eq!(db.update(&i_frame, 100), PowerKeyEvent::Released);
    Ok(())
}

#[test]
fn touch_mutation_killers_cover_affine_arithmetic_and_prepress_jump_boundaries() {
    // Kills `||` -> `&&` in TouchPoint::from_f32_clamped: +Inf must clamp to 0 (not 799/479).
    assert_eq!(
        TouchPoint::from_f32_clamped(f32::INFINITY, 100.0),
        TouchPoint { x: 0, y: 100 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(100.0, f32::INFINITY),
        TouchPoint { x: 100, y: 0 }
    );

    // Kills `-` -> `+` in from_matrix det (a*e - b*d = 4 - 4 = 0, whereas 4 + 4 = 8).
    assert_eq!(
        TouchCalibration::from_matrix([1.0, 2.0, 0.0, 2.0, 4.0, 0.0]),
        Err(TouchCalError::SingularMatrix)
    );
    // Kills `*` -> `+` in from_matrix b*d (3*1 - 1*2 = 1 != 0, whereas 3*1 - (1+2) = 0).
    assert!(TouchCalibration::from_matrix([3.0, 1.0, 0.0, 2.0, 1.0, 0.0]).is_ok());
    // Kills `<` -> `<=` in from_matrix (det == MIN_CAL_DET exactly must succeed).
    assert!(TouchCalibration::from_matrix([MIN_CAL_DET, 0.0, 0.0, 0.0, 1.0, 0.0]).is_ok());

    // Kills `||` -> `&&` in solve_5_point non-finite check when raw is ALSO out of range.
    let targets_nan_x = [
        (f32::NAN, 40.0),
        (760.0, 40.0),
        (760.0, 440.0),
        (40.0, 440.0),
        (400.0, 240.0),
    ];
    let oob_raw = [
        RawTouchSample { x: 2000, y: 100 },
        RawTouchSample::new(80, 90),
        RawTouchSample::new(80, 870),
        RawTouchSample::new(920, 870),
        RawTouchSample::new(500, 480),
    ];
    assert_eq!(
        TouchCalibration::solve_5_point(targets_nan_x, oob_raw),
        Err(TouchCalError::NonFiniteInput)
    );

    // Kills `*` -> `+` in determinant() and `+`/`*` mutations in map() off-diagonals.
    let cal_res = TouchCalibration::from_matrix([2.0, 0.5, 10.0, 0.25, 1.5, 20.0]);
    assert!(cal_res.is_ok());
    if let Ok(cal) = cal_res {
        // det = 2.0 * 1.5 - 0.5 * 0.25 = 2.875 (whereas 2.0 + 1.5 - 0.125 = 3.375)
        assert!((cal.determinant() - 2.875).abs() < 1e-6);
        // x = 2.0*100 + 0.5*200 + 10 = 310; y = 0.25*100 + 1.5*200 + 20 = 345
        assert_eq!(
            cal.map(RawTouchSample::new(100, 200)),
            TouchPoint { x: 310, y: 345 }
        );
    }

    // Kills pre-press JUMP_MAX `>` -> `>=` (X and Y) and `>` -> `==` (Y) in Dsx1128Debouncer.
    let mut db = Dsx1128Debouncer::default();
    // Exact JUMP_MAX (48) step in X during pre-press MUST NOT reset streak (4th emits Down).
    assert_eq!(db.process(RawTouchSample::new(200, 200)), TouchEvent::None);
    assert_eq!(
        db.process(RawTouchSample::new(200 + JUMP_MAX, 200)),
        TouchEvent::None
    );
    assert_eq!(
        db.process(RawTouchSample::new(200 + JUMP_MAX, 200 + JUMP_MAX)),
        TouchEvent::None
    );
    assert!(matches!(
        db.process(RawTouchSample::new(200 + JUMP_MAX, 200 + JUMP_MAX)),
        TouchEvent::Down(_)
    ));

    // Pre-press Y jump of JUMP_MAX + 10 (58 != 48) MUST reset streak to 1.
    db.reset();
    assert_eq!(db.process(RawTouchSample::new(300, 300)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(300, 300)), TouchEvent::None);
    assert_eq!(db.process(RawTouchSample::new(300, 300)), TouchEvent::None);
    // 4th sample jumps +58 in Y -> resets streak to 1 instead of emitting Down.
    assert_eq!(
        db.process(RawTouchSample::new(300, 300 + JUMP_MAX + 10)),
        TouchEvent::None
    );
    assert!(!db.is_pressed());
    assert_eq!(
        db.process(RawTouchSample::new(300, 300 + JUMP_MAX + 10)),
        TouchEvent::None
    );
    assert_eq!(
        db.process(RawTouchSample::new(300, 300 + JUMP_MAX + 10)),
        TouchEvent::None
    );
    assert!(matches!(
        db.process(RawTouchSample::new(300, 300 + JUMP_MAX + 10)),
        TouchEvent::Down(_)
    ));
}

#[test]
fn touch_plausibility_uses_y_row_scale_for_anisotropic_translation() {
    let reference = TouchCalibration::from_matrix([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let anisotropic = TouchCalibration::from_matrix([1.5, 0.0, 0.0, 0.0, 0.5, 200.0]);
    let within_bound = TouchCalibration::from_matrix([1.5, 0.0, 0.0, 0.0, 0.5, 100.0]);
    assert!(reference.is_ok());
    assert!(anisotropic.is_ok());
    assert!(within_bound.is_ok());
    if let (Ok(reference), Ok(anisotropic), Ok(within_bound)) =
        (reference, anisotropic, within_bound)
    {
        // Y scale = 0.5 => max Y shift = 240 * 0.5 = 120 px.
        // 200 px exceeds the Y-row bound (but would pass under the X row's 360 px bound).
        assert!(!anisotropic.is_plausible_against(&reference));
        assert!(within_bound.is_plausible_against(&reference));
    }
}

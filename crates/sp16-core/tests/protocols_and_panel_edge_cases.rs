use sp16_core::panel::{MonoLed, PANEL_TX_STRIP_LEDS_IDX};
use sp16_core::{
    crc16_x25, encode_beat_packet, encode_keepalive_packet, encode_status_packet, parse_packet,
    unswab32_rx, ControlId, Dac7811Code, DimLevel, Dsx1128Debouncer, LampFrame, LedLevel,
    MidiMessage, PanelRxError, PanelRxFrame, PanelTxFrame, PowerKeyDebouncer, PowerKeyEvent,
    ProDjLinkError, ProDjLinkPacket, RawMidiParser, RawTouchSample, StaleMidiFilter, SyncGuard,
    SyncGuardError, TouchCalError, TouchCalibration, TouchEvent, TouchPoint, DAC7811_CTRL_LOAD,
    DAC7811_MAX_CODE, DAC7811_MIN_CODE, DEBOUNCE_SAMPLES, DIN_MIDI_BAUD, DIN_MIDI_US_PER_BYTE,
    JUMP_MAX, MIDI_STALE_DROP_US, MIN_CAL_RAW_SPAN, PANEL_CRC_LEN, PANEL_FRAME_LEN,
    PANEL_FRAME_WORDS, PANEL_LED_COUNT, PANEL_RX_HEADER, PANEL_TICK_MS, PANEL_TX_DIMMER_IDX,
    PANEL_TX_HARD_MUTE_IDX, PANEL_TX_HEADER, PANEL_TX_STANDBY_ACK_IDX, PANEL_TX_SYNC_IDX,
    PANEL_TX_SYNC_MARKER, POWER_DEBOUNCE_FRAMES, POWER_SHEET_HOLD_MS, PRO_DJ_LINK_BEAT_LEN,
    PRO_DJ_LINK_BEAT_PORT, PRO_DJ_LINK_FLOOD_MAX_PKTS, PRO_DJ_LINK_FLOOD_WINDOW_US,
    PRO_DJ_LINK_KEEPALIVE_LEN, PRO_DJ_LINK_KEEPALIVE_PORT, PRO_DJ_LINK_MAGIC,
    PRO_DJ_LINK_MAX_PACKET_LEN, PRO_DJ_LINK_NEUTRAL_PITCH, PRO_DJ_LINK_STATUS_MIN_LEN,
    PRO_DJ_LINK_STATUS_PORT, PRO_DJ_LINK_UNKNOWN_BPM_X100, RAW_IDLE_THRESHOLD, RAW_TOUCH_MAX,
    SCREEN_HEIGHT, SCREEN_MAX_X, SCREEN_MAX_Y, SCREEN_WIDTH, SPI_DIMMER_MAX, SPI_DIMMER_MIN,
    SPI_LED_RGB_MAX, SYNC_GUARD_MAX_BPM_X100, SYNC_GUARD_MAX_STEP_PERCENT, SYNC_GUARD_MIN_BPM_X100,
    TX_HARD_MUTE_FRAME, TX_HARD_MUTE_FRAME_SWAB32,
};

fn seal_rx(raw: &mut [u8; PANEL_FRAME_LEN]) {
    raw[0] = PANEL_RX_HEADER;
    let crc = crc16_x25(&raw[..PANEL_CRC_LEN]);
    raw[124] = (crc & 0xFF) as u8;
    raw[125] = (crc >> 8) as u8;
}

fn idle_rx() -> [u8; PANEL_FRAME_LEN] {
    let mut raw = [0u8; PANEL_FRAME_LEN];
    raw[1..=5].copy_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x10]);
    seal_rx(&mut raw);
    raw
}

fn parse_rx(raw: &mut [u8; PANEL_FRAME_LEN]) -> Result<PanelRxFrame, PanelRxError> {
    seal_rx(raw);
    PanelRxFrame::parse(raw)
}

fn swab32(bytes: &[u8; PANEL_FRAME_LEN]) -> [u32; PANEL_FRAME_WORDS] {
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

#[test]
fn panel_rx_active_high_edges_crc_and_tx_bank_clamping() -> Result<(), String> {
    // Idle frame: active-HIGH buttons all released (0x00), POWER active-LOW released (0x10), zero touch idle.
    let idle = parse_rx(&mut idle_rx()).map_err(|e| format!("{e:?}"))?;
    assert_eq!(idle.buttons(), [0x00, 0x00, 0x00, 0x00, 0x10]);
    assert!(!idle.power_pressed());
    assert!(!idle.is_shift_pressed());
    assert!(!idle.is_button_pressed(0, 0));
    assert!(!idle.is_button_pressed(6, 0));
    assert!(!idle.is_button_pressed(1, 8));
    assert!(!idle.is_control_pressed(ControlId::StepBtn(64)));
    assert_eq!(idle.step_buttons_mask(), 0);
    assert_eq!(idle.bar_buttons_mask(), 0);
    assert_eq!(idle.raw_touch(), RawTouchSample::new(0, 0));
    assert!(idle.raw_touch().is_idle());
    assert!(!idle.hard_mute_echo());

    // Press each tactile byte bit one at a time and verify edge semantics.
    for byte_idx in 1..=5usize {
        for bit in 0..8u8 {
            let mut raw = idle_rx();
            if byte_idx == 5 && bit == 4 {
                raw[byte_idx] &= !(1u8 << bit);
            } else {
                raw[byte_idx] |= 1u8 << bit;
            }
            let rx = parse_rx(&mut raw).map_err(|e| format!("{e:?}"))?;
            assert!(rx.is_button_pressed(byte_idx, bit));
            assert!(!rx.is_button_pressed(byte_idx, (bit + 1) & 7));
            if byte_idx == 5 && bit == 4 {
                assert_eq!(rx.buttons()[byte_idx - 1], 0x00);
                assert!(rx.power_pressed());
            } else if byte_idx == 5 {
                assert_eq!(rx.buttons()[byte_idx - 1], 0x10 | (1u8 << bit));
                assert!(!rx.power_pressed());
            } else {
                assert_eq!(rx.buttons()[byte_idx - 1], 1u8 << bit);
            }
        }
    }

    // Active-HIGH transition matrix: idle -> press -> release for key mapped controls.
    let mut raw = idle_rx();
    raw[1] = 0x02 | 0x08 | 0x80; // SelectorPush, Home, Scale
    raw[2] = 0x01 | 0x08 | 0x40; // Shift, Play, Scene
    raw[3] = 0x01; // Step 1
    raw[4] = 0x80; // Step 16
    raw[5] = 0x10 | 0x01 | 0x20; // Bar 1, AfsActive, POWER released (bit 4 stays 1)
    let rx = parse_rx(&mut raw).map_err(|e| format!("{e:?}"))?;
    assert!(rx.is_shift_pressed());
    assert!(!rx.power_pressed());
    assert!(rx.is_control_pressed(ControlId::SelectorPush));
    assert!(rx.is_control_pressed(ControlId::HomeBtn));
    assert!(rx.is_control_pressed(ControlId::ScaleBtn));
    assert!(!rx.is_control_pressed(ControlId::BackBtn));
    assert!(rx.is_control_pressed(ControlId::TransportPlay));
    assert!(rx.is_control_pressed(ControlId::SceneBtn));
    assert!(!rx.is_control_pressed(ControlId::PatternBtn));
    assert!(rx.is_control_pressed(ControlId::StepBtn(0)));
    assert!(rx.is_control_pressed(ControlId::StepBtn(15)));
    assert!(rx.is_control_pressed(ControlId::BarBtn(0)));
    assert!(rx.is_control_pressed(ControlId::AfsActiveBtn));
    assert!(!rx.is_control_pressed(ControlId::UsbStopBtn));
    assert_eq!(rx.step_buttons_mask(), 0x8001);
    assert_eq!(rx.bar_buttons_mask(), 0x01);

    // Bad payloads: header mismatch and CRC-16/X-25 corruption rejection on every data byte.
    let mut bad_hdr = idle_rx();
    bad_hdr[0] = PANEL_TX_HEADER;
    assert_eq!(
        PanelRxFrame::parse(&bad_hdr),
        Err(PanelRxError::InvalidHeader {
            found: PANEL_TX_HEADER
        })
    );
    let mut bad_crc = idle_rx();
    bad_crc[124] ^= 0x01;
    assert!(matches!(
        PanelRxFrame::parse(&bad_crc),
        Err(PanelRxError::CrcMismatch { .. })
    ));
    for pos in 1..PANEL_CRC_LEN {
        let mut corrupted = idle_rx();
        corrupted[pos] ^= 0x80;
        assert!(matches!(
            PanelRxFrame::parse(&corrupted),
            Err(PanelRxError::CrcMismatch { .. })
        ));
    }
    assert_eq!(crc16_x25(b"123456789"), 0x906E);
    assert_eq!(crc16_x25(&[]), 0x0000);

    // SPI_CS_WORD swab32 round-trip.
    let mut rich = idle_rx();
    rich[0x2C..=0x2F].copy_from_slice(&[0x01, 0x23, 0x02, 0x34]);
    rich[0x26..=0x2B].copy_from_slice(&[0x00, 0x2A, 0x01, 0x00, 0x02, 0x00]);
    seal_rx(&mut rich);
    let sealed = rich;
    let words = swab32(&sealed);
    assert_eq!(unswab32_rx(&words), sealed);
    let parsed = PanelRxFrame::parse_swab32(&words).map_err(|e| format!("{e:?}"))?;
    assert_eq!(parsed.raw_touch(), RawTouchSample::new(0x0123, 0x0234));
    assert_eq!(parsed.pots(), [42, 256, 512]);
    assert_eq!(parsed.raw_bytes(), &sealed);

    // TX frame: step RGB TX[1..=48] and pad RGB TX[49..=96], clamped <= 74.
    assert_eq!(PANEL_LED_COUNT, 96);
    let mut tx = PanelTxFrame::new_hard_mute();
    assert!(!tx.set_led(PANEL_LED_COUNT, LedLevel::MAX));
    for step in 0..16usize {
        assert!(tx.set_step_rgb(step, [255, 100, step as u8]));
    }
    assert!(!tx.set_step_rgb(16, [0, 0, 0]));
    for pad in 0..16usize {
        assert!(tx.set_pad_rgb(pad, [step_u8(pad), 255, 0]));
    }
    assert!(!tx.set_pad_rgb(16, [0, 0, 0]));
    let frame = tx.seal();
    assert_eq!(frame[0], PANEL_TX_HEADER);
    assert_eq!(&frame[1..=3], &[SPI_LED_RGB_MAX, SPI_LED_RGB_MAX, 0]);
    assert_eq!(&frame[46..=48], &[SPI_LED_RGB_MAX, SPI_LED_RGB_MAX, 15]);
    assert_eq!(&frame[49..=51], &[0, 74, 0]);
    assert_eq!(&frame[94..=96], &[45, 74, 0]);
    for &b in &frame[1..=96] {
        assert!(b <= SPI_LED_RGB_MAX);
    }
    assert_eq!(frame[PANEL_TX_HARD_MUTE_IDX], 1);
    assert_eq!(frame[PANEL_TX_STANDBY_ACK_IDX], 0);
    assert_eq!(frame[PANEL_TX_DIMMER_IDX], SPI_DIMMER_MIN);
    assert_eq!(frame[PANEL_TX_SYNC_IDX], PANEL_TX_SYNC_MARKER);
    assert_eq!(
        u16::from_le_bytes([frame[124], frame[125]]),
        crc16_x25(&frame[..PANEL_CRC_LEN])
    );
    assert_eq!(unswab32_rx(&tx.seal_swab32()), frame);
    assert_eq!(TX_HARD_MUTE_FRAME, PanelTxFrame::new_hard_mute().seal());
    assert_eq!(unswab32_rx(&TX_HARD_MUTE_FRAME_SWAB32), TX_HARD_MUTE_FRAME);

    // Touch-strip LEDs, mono LEDs, dim flags, dimmer, hard mute, standby ack.
    let mut tx2 = PanelTxFrame::default();
    tx2.set_strip_leds(0xA5);
    tx2.set_dimmer(DimLevel::clamped(0));
    tx2.set_hard_mute(false);
    tx2.set_standby_ack(true);
    tx2.set_mono_led(MonoLed::StripLed1, true, false);
    tx2.set_mono_led(MonoLed::Play, true, true);
    tx2.set_mono_led(MonoLed::Play, false, true);
    tx2.set_dim_flags([0x11, 0x22, 0x33]);
    assert_eq!(tx2.dim_flags(), [0x11, 0x22, 0x33]);
    let f2 = tx2.seal();
    assert_eq!(f2[PANEL_TX_STRIP_LEDS_IDX], 0xA5);
    assert_eq!(f2[PANEL_TX_DIMMER_IDX], SPI_DIMMER_MIN);
    assert_eq!(f2[PANEL_TX_HARD_MUTE_IDX], 0);
    assert_eq!(f2[PANEL_TX_STANDBY_ACK_IDX], 1);
    assert_eq!(f2[98] & 0x01, 0x01);
    assert_eq!(f2[100] & (1 << 4), 0);
    assert_eq!(f2[107] & (1 << 4), 0x10);
    assert_eq!(f2[105..=107], [0x11, 0x22, 0x33]);
    for idx in 0..8u8 {
        assert!(MonoLed::strip_led(idx).is_some());
    }
    assert!(MonoLed::strip_led(8).is_none());
    let wl = MonoLed::AfsActive.wire_location();
    assert_eq!((wl.0, wl.1, wl.2), (101, 3, None));
    Ok(())
}

fn step_u8(pad: usize) -> u8 {
    (pad * 3) as u8
}

#[test]
fn power_debouncer_exact_50ms_hold_and_invalid_frame_edges() -> Result<(), String> {
    assert_eq!(PANEL_TICK_MS, 3);
    assert!(u32::from(PANEL_TICK_MS) * u32::from(POWER_DEBOUNCE_FRAMES) >= 50);
    assert_eq!(POWER_SHEET_HOLD_MS, 1500);

    let mut pressed_raw = idle_rx();
    pressed_raw[5] &= !0x10;
    seal_rx(&mut pressed_raw);
    let pressed = PanelRxFrame::parse(&pressed_raw).map_err(|e| format!("{e:?}"))?;
    let idle = PanelRxFrame::parse(&idle_rx()).map_err(|e| format!("{e:?}"))?;

    // Pressed before any idle observation is ignored forever.
    let mut db = PowerKeyDebouncer::default();
    for _ in 0..100 {
        assert_eq!(db.update_3ms(&pressed), PowerKeyEvent::None);
    }
    assert!(!db.idle_observed());
    assert!(!db.is_debounced_pressed());
    assert_eq!(db.consecutive_frames(), 0);
    assert_eq!(db.held_ms(), 0);

    // Observe idle, then exactly 17 consecutive frames confirm debounced press.
    assert_eq!(db.update_3ms(&idle), PowerKeyEvent::None);
    assert!(db.idle_observed());
    for i in 0..POWER_DEBOUNCE_FRAMES - 1 {
        assert_eq!(db.update_3ms(&pressed), PowerKeyEvent::None);
        assert_eq!(db.consecutive_frames(), u32::from(i) + 1);
    }
    assert_eq!(db.update_3ms(&pressed), PowerKeyEvent::DebouncedPress);
    assert!(db.is_debounced_pressed());
    assert_eq!(
        db.held_ms(),
        u32::from(PANEL_TICK_MS) * u32::from(POWER_DEBOUNCE_FRAMES)
    );
    assert!(!db.power_sheet_triggered());

    // Invalid CRC frames do not drop an already-confirmed press.
    db.on_invalid_frame();
    assert!(db.is_debounced_pressed());
    assert_eq!(db.consecutive_frames(), u32::from(POWER_DEBOUNCE_FRAMES));

    // Continue holding until 1500 ms sheet hold triggers exactly once.
    let mut sheet_count = 0u32;
    let mut frames = 0u32;
    while !db.power_sheet_triggered() && frames < 1000 {
        if db.update_3ms(&pressed) == PowerKeyEvent::PowerSheetRequested {
            sheet_count += 1;
        }
        frames += 1;
    }
    assert_eq!(sheet_count, 1);
    assert!(db.held_ms() >= 1500);
    for _ in 0..5 {
        assert_eq!(db.update_3ms(&pressed), PowerKeyEvent::None);
    }
    assert_eq!(db.update_3ms(&idle), PowerKeyEvent::Released);
    assert_eq!(db.update_3ms(&idle), PowerKeyEvent::None);
    assert!(!db.is_debounced_pressed());
    assert!(!db.power_sheet_triggered());

    // Pre-confirm invalid frame resets streak; tick_ms = 0 never advances hold time.
    let mut db2 = PowerKeyDebouncer::new();
    assert_eq!(db2.update(&idle, 0), PowerKeyEvent::None);
    for _ in 0..10 {
        assert_eq!(db2.update(&pressed, 0), PowerKeyEvent::None);
    }
    assert_eq!(db2.consecutive_frames(), 10);
    assert_eq!(db2.held_ms(), 0);
    db2.on_invalid_frame();
    assert_eq!(db2.consecutive_frames(), 0);
    assert_eq!(db2.held_ms(), 0);

    // Large tick: confirmation frame immediately crosses 1500 ms -> PowerSheetRequested.
    for _ in 0..POWER_DEBOUNCE_FRAMES - 1 {
        assert_eq!(db2.update(&pressed, 100), PowerKeyEvent::None);
    }
    assert_eq!(
        db2.update(&pressed, 100),
        PowerKeyEvent::PowerSheetRequested
    );
    assert!(db2.power_sheet_triggered());
    assert_eq!(db2.update(&pressed, 0), PowerKeyEvent::None);
    assert_eq!(db2.update(&idle, 0), PowerKeyEvent::Released);

    // Release before debounce confirms emits None, not Released.
    let mut db3 = PowerKeyDebouncer::new();
    assert_eq!(db3.update_3ms(&idle), PowerKeyEvent::None);
    for _ in 0..5 {
        assert_eq!(db3.update_3ms(&pressed), PowerKeyEvent::None);
    }
    assert_eq!(db3.update_3ms(&idle), PowerKeyEvent::None);
    assert!(!db3.is_debounced_pressed());
    Ok(())
}

#[test]
fn dsx1128_calibration_affine_debounce_jump_and_live_rec_touch_edges() -> Result<(), String> {
    assert_eq!(DEBOUNCE_SAMPLES, 4);
    assert_eq!(JUMP_MAX, 48);
    assert_eq!((SCREEN_WIDTH, SCREEN_HEIGHT), (800, 480));
    assert_eq!((SCREEN_MAX_X, SCREEN_MAX_Y), (799, 479));

    // TouchPoint / RawTouchSample clamping edges.
    assert_eq!(
        TouchPoint::from_f32_clamped(-5.0, 1000.0),
        TouchPoint { x: 0, y: 479 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(f32::NAN, f32::NEG_INFINITY),
        TouchPoint { x: 0, y: 0 }
    );
    assert_eq!(
        TouchPoint::from_f32_clamped(f32::INFINITY, f32::INFINITY),
        TouchPoint { x: 0, y: 0 }
    );
    assert_eq!(
        TouchPoint::new_clamped(900, 600),
        TouchPoint { x: 799, y: 479 }
    );
    assert_eq!(
        RawTouchSample::new(5000, 5000),
        RawTouchSample {
            x: RAW_TOUCH_MAX,
            y: RAW_TOUCH_MAX
        }
    );
    assert!(RawTouchSample::new(20, 20).is_idle());
    assert!(!RawTouchSample::new(21, 0).is_idle());
    assert!(RawTouchSample::new(21, 0).is_active());
    assert!(!RawTouchSample { x: 1024, y: 0 }.is_in_range());
    assert_eq!(
        RawTouchSample { x: 1024, y: 0 }.clamped(),
        RawTouchSample { x: 1023, y: 0 }
    );

    // Affine calibration validation.
    let factory = TouchCalibration::factory_default();
    assert_eq!(factory, TouchCalibration::default());
    assert!((factory.determinant() - (-720.0 / 868.0 * 405.0 / 779.0)).abs() < 1e-4);
    assert_eq!(
        TouchCalibration::from_matrix([f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]),
        Err(TouchCalError::NonFiniteInput)
    );
    assert_eq!(
        TouchCalibration::from_matrix([f32::INFINITY, 0.0, 0.0, 0.0, 1.0, 0.0]),
        Err(TouchCalError::NonFiniteInput)
    );
    assert_eq!(
        TouchCalibration::from_matrix([1.0, 2.0, 0.0, 2.0, 4.0, 0.0]),
        Err(TouchCalError::SingularMatrix)
    );
    let skewed = TouchCalibration::from_matrix([0.5, 0.0, 10.0, 0.0, 0.5, 20.0])
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(skewed.matrix(), [0.5, 0.0, 10.0, 0.0, 0.5, 20.0]);
    assert_eq!(
        skewed.map(RawTouchSample::new(100, 200)),
        TouchPoint { x: 60, y: 120 }
    );
    assert_eq!(
        skewed.map(RawTouchSample::new(5000, 5000)),
        TouchPoint { x: 522, y: 479 }
    );

    // 5-point solve validation: non-finite, out-of-range raw, insufficient spans.
    let raw5 = [
        RawTouchSample::new(100, 100),
        RawTouchSample::new(600, 100),
        RawTouchSample::new(350, 350),
        RawTouchSample::new(100, 600),
        RawTouchSample::new(600, 600),
    ];
    let target5 = [
        (10.0, 10.0),
        (710.0, 10.0),
        (360.0, 210.0),
        (10.0, 410.0),
        (710.0, 410.0),
    ];
    let mut bad_t = target5;
    bad_t[2].0 = f32::NAN;
    assert_eq!(
        TouchCalibration::solve_5_point(bad_t, raw5),
        Err(TouchCalError::NonFiniteInput)
    );
    let mut bad_raw = raw5;
    bad_raw[3] = RawTouchSample { x: 2000, y: 100 };
    assert_eq!(
        TouchCalibration::solve_5_point(target5, bad_raw),
        Err(TouchCalError::RawOutOfRange)
    );
    let narrow_x = [
        RawTouchSample::new(300, 100),
        RawTouchSample::new(300 + MIN_CAL_RAW_SPAN - 1, 100),
        RawTouchSample::new(300, 350),
        RawTouchSample::new(300, 600),
        RawTouchSample::new(450, 600),
    ];
    assert_eq!(
        TouchCalibration::solve_5_point(target5, narrow_x),
        Err(TouchCalError::InsufficientRawSpan)
    );
    let narrow_y = [
        RawTouchSample::new(100, 300),
        RawTouchSample::new(600, 300),
        RawTouchSample::new(600, 300 + MIN_CAL_RAW_SPAN - 1),
        RawTouchSample::new(100, 450),
        RawTouchSample::new(300, 450),
    ];
    assert_eq!(
        TouchCalibration::solve_5_point(target5, narrow_y),
        Err(TouchCalError::InsufficientRawSpan)
    );
    let flat_targets = [(10.0, 50.0); 5];
    assert_eq!(
        TouchCalibration::solve_5_point(flat_targets, raw5),
        Err(TouchCalError::SingularMatrix)
    );
    let solved = TouchCalibration::solve_5_point(target5, raw5).map_err(|e| format!("{e:?}"))?;
    let p = solved.map(raw5[2]);
    assert!(p.x.abs_diff(360) <= 1 && p.y.abs_diff(210) <= 1);
    assert!(solved.determinant().is_finite());

    // Factory map endpoints.
    assert_eq!(
        factory.map(RawTouchSample::new(940, 87)),
        TouchPoint { x: 40, y: 29 }
    );
    assert_eq!(
        factory.map(RawTouchSample::new(940, 866)),
        TouchPoint { x: 40, y: 434 }
    );
    assert_eq!(
        factory.map(RawTouchSample::new(72, 866)),
        TouchPoint { x: 760, y: 434 }
    );

    // Dsx1128 4-sample debounce + JUMP_MAX=48 pre-press and pressed rejection.
    let mut deb = Dsx1128Debouncer::new(factory);
    assert_eq!(deb.calibration(), factory);
    vec_idle_sequence(&mut deb);
    let base = RawTouchSample::new(549, 500);
    let mut down_pt = None;
    for i in 0..DEBOUNCE_SAMPLES {
        let ev = deb.process(base);
        if i + 1 < DEBOUNCE_SAMPLES {
            assert_eq!(ev, TouchEvent::None);
            assert!(!deb.is_pressed());
        } else if let TouchEvent::Down(pt) = ev {
            down_pt = Some(pt);
        } else {
            return Err(format!(
                "expected Down on final debounce sample, got {ev:?}"
            ));
        }
    }
    assert!(deb.is_pressed());
    assert_eq!(deb.last_point(), down_pt);

    // Small move emits Move and updates last_point.
    let moved = RawTouchSample::new(549 + JUMP_MAX, 500 + JUMP_MAX);
    let ev = deb.process(moved);
    assert!(matches!(ev, TouchEvent::Move(_)));
    assert_eq!(deb.last_point(), Some(factory.map(moved)));
    // Jumps > 48 in X or Y are rejected while pressed and preserve last_point.
    let last_before = deb.last_point();
    assert_eq!(
        deb.process(RawTouchSample::new(549 + JUMP_MAX + 49, 500 + JUMP_MAX)),
        TouchEvent::None
    );
    assert_eq!(
        deb.process(RawTouchSample::new(549 + JUMP_MAX, 500 + JUMP_MAX + 49)),
        TouchEvent::None
    );
    assert_eq!(deb.last_point(), last_before);
    // Exact 48 move accepted again.
    let exact = RawTouchSample::new(549 + JUMP_MAX * 2, 500 + JUMP_MAX * 2);
    assert!(matches!(deb.process(exact), TouchEvent::Move(_)));

    // Release requires 4 idle samples -> Up.
    for i in 0..DEBOUNCE_SAMPLES {
        let ev = deb.process(RawTouchSample::IDLE);
        if i + 1 < DEBOUNCE_SAMPLES {
            assert_eq!(ev, TouchEvent::None);
            assert!(deb.is_pressed());
        } else {
            assert_eq!(ev, TouchEvent::Up);
        }
    }
    assert!(!deb.is_pressed());
    assert_eq!(deb.last_point(), None);

    // Pre-press jump >48 restarts streak at count 1 and never emits Down early.
    let mut deb2 = Dsx1128Debouncer::default();
    for _ in 0..DEBOUNCE_SAMPLES - 1 {
        assert_eq!(deb2.process(base), TouchEvent::None);
    }
    assert_eq!(
        deb2.process(RawTouchSample::new(549, 500 + JUMP_MAX + 1)),
        TouchEvent::None
    );
    assert!(!deb2.is_pressed());
    for _ in 0..DEBOUNCE_SAMPLES - 2 {
        assert_eq!(
            deb2.process(RawTouchSample::new(549, 500 + JUMP_MAX + 1)),
            TouchEvent::None
        );
    }
    assert!(matches!(
        deb2.process(RawTouchSample::new(549, 500 + JUMP_MAX + 1)),
        TouchEvent::Down(_)
    ));
    assert!(deb2.is_pressed());
    // reset() clears state and calibration swap is honored.
    deb2.reset();
    assert!(!deb2.is_pressed());
    deb2.set_calibration(skewed);
    assert_eq!(deb2.calibration(), skewed);

    // Out-of-range sample treated like idle/release.
    let mut deb3 = Dsx1128Debouncer::new(factory);
    for _ in 0..DEBOUNCE_SAMPLES {
        let _ = deb3.process(RawTouchSample::new(300, 300));
    }
    assert!(deb3.is_pressed());
    let oob = RawTouchSample { x: 1024, y: 300 };
    assert!(!oob.is_in_range());
    for i in 0..DEBOUNCE_SAMPLES {
        let ev = deb3.process(oob);
        if i + 1 < DEBOUNCE_SAMPLES {
            assert_eq!(ev, TouchEvent::None);
        } else {
            assert_eq!(ev, TouchEvent::Up);
        }
    }
    Ok(())
}

fn vec_idle_sequence(deb: &mut Dsx1128Debouncer) {
    for _ in 0..8 {
        assert_eq!(
            deb.process(RawTouchSample::new(RAW_IDLE_THRESHOLD, 0)),
            TouchEvent::None
        );
    }
    assert!(!deb.is_pressed());
}

#[test]
fn raw_midi_spp_sysex_realtime_running_status_and_stale_filter() -> Result<(), String> {
    assert_eq!(DIN_MIDI_BAUD, 31_250);
    assert_eq!(DIN_MIDI_US_PER_BYTE, 320);
    assert_eq!(MIDI_STALE_DROP_US, 50_000);

    // 0xF2 Song Position Pointer: 14-bit LSB/MSB with interleaved realtime.
    let mut p = RawMidiParser::new();
    assert_eq!(p.feed(0x94), None); // running status set
    assert_eq!(p.running_status(), Some(0x94));
    assert_eq!(p.feed(0xF2), None);
    assert_eq!(p.running_status(), None); // SPP cancels running status
    assert_eq!(p.feed(0x01), None); // LSB
    assert_eq!(p.feed(0xF8), Some(MidiMessage::Clock)); // interleaved realtime
    assert_eq!(
        p.feed(0x02),
        Some(MidiMessage::SongPositionPointer { beats_16th: 0x0101 })
    );
    // After SPP completes, data bytes are ignored (running status still None).
    assert_eq!(p.feed(0x55), None);
    assert_eq!(p.feed(0x66), None);

    // Realtime between SPP data bytes does not break pending SPP.
    assert_eq!(p.feed(0xF2), None);
    assert_eq!(p.feed(0x7F), None);
    assert_eq!(p.feed(0xFA), Some(MidiMessage::Start));
    assert_eq!(
        p.feed(0x7F),
        Some(MidiMessage::SongPositionPointer { beats_16th: 0x3FFF })
    );

    // Non-realtime status cancels pending SPP.
    assert_eq!(p.feed(0xF2), None);
    assert_eq!(p.feed(0x10), None);
    assert_eq!(p.feed(0x90), None);
    assert_eq!(p.feed(60), None);
    assert_eq!(
        p.feed(100),
        Some(MidiMessage::NoteOn {
            ch: 0,
            note: 60,
            vel: 100
        })
    );

    // Running status cancellation by System Common and SysEx.
    for cancel in [0xF1u8, 0xF3, 0xF4, 0xF5, 0xF6, 0xF0, 0xF7] {
        let mut parser = RawMidiParser::new();
        assert_eq!(parser.feed(0x93), None);
        assert_eq!(parser.running_status(), Some(0x93));
        assert_eq!(parser.feed(cancel), None);
        assert_eq!(parser.running_status(), None);
        assert_eq!(parser.feed(60), None);
        assert_eq!(parser.feed(64), None);
    }

    // Long SysEx discard with interleaved realtime; non-realtime status terminates it.
    let mut sysex = RawMidiParser::new();
    assert_eq!(sysex.feed(0x92), None);
    assert_eq!(sysex.feed(0xF0), None);
    assert!(sysex.in_sysex());
    assert_eq!(sysex.running_status(), None);
    for i in 0..4096u32 {
        let data = (i & 0x7F) as u8;
        if i % 257 == 0 {
            assert_eq!(sysex.feed(0xF8), Some(MidiMessage::Clock));
        } else if i % 1009 == 0 {
            assert_eq!(sysex.feed(0xFC), Some(MidiMessage::Stop));
        } else {
            assert_eq!(sysex.feed(data), None);
        }
        assert!(sysex.in_sysex());
    }
    assert_eq!(sysex.feed(0xF7), None);
    assert!(!sysex.in_sysex());
    assert_eq!(sysex.feed(0xF0), None);
    assert_eq!(sysex.feed(0x55), None);
    // New channel status ends unclosed SysEx and starts fresh message.
    assert_eq!(sysex.feed(0x81), None);
    assert!(!sysex.in_sysex());
    assert_eq!(sysex.feed(44), None);
    assert_eq!(
        sysex.feed(77),
        Some(MidiMessage::NoteOff {
            ch: 1,
            note: 44,
            vel: 77
        })
    );

    // ProgramChange running status + consumed ChannelPressure/PolyAftertouch/PitchBend.
    let mut p2 = RawMidiParser::new();
    assert_eq!(p2.feed(0xC5), None);
    assert_eq!(
        p2.feed(12),
        Some(MidiMessage::ProgramChange { ch: 5, program: 12 })
    );
    assert_eq!(
        p2.feed(34),
        Some(MidiMessage::ProgramChange { ch: 5, program: 34 })
    );
    assert_eq!(p2.feed(0xD2), None);
    assert_eq!(p2.feed(100), None); // channel pressure consumed, running status kept
    assert_eq!(p2.running_status(), Some(0xD2));
    assert_eq!(p2.feed(0xA3), None);
    assert_eq!(p2.feed(10), None);
    assert_eq!(
        p2.feed(20),
        Some(MidiMessage::PolyAftertouch {
            channel: 3,
            note: 10,
            pressure: 20,
        })
    );
    assert_eq!(p2.running_status(), Some(0xA3));
    assert_eq!(p2.feed(0xE4), None);
    assert_eq!(p2.feed(1), None);
    assert_eq!(
        p2.feed(2),
        Some(MidiMessage::PitchBend {
            channel: 4,
            value: ((2i16 << 7) | 1i16) - 8192,
        })
    );
    assert_eq!(p2.running_status(), Some(0xE4));
    // Undefined realtime (F9/FD/FE/FF) ignored without disturbing state.
    for &rt in &[0xF9u8, 0xFD, 0xFE, 0xFF] {
        assert_eq!(p2.feed(rt), None);
    }
    // Exhaustive 0x00..=0xFF byte sweep never panics.
    let mut sweep = RawMidiParser::new();
    for byte in 0u16..=255 {
        let _ = sweep.feed(byte as u8);
    }
    for _ in 0..2048 {
        let _ = sweep.feed((byte_seed() & 0xFF) as u8);
    }

    // StaleMidiFilter: exact 50ms accepted, 50001us dropped, realtime always allowed.
    let note = MidiMessage::NoteOn {
        ch: 0,
        note: 60,
        vel: 100,
    };
    let mut f = StaleMidiFilter::new();
    assert_eq!(f.max_age_us(), MIDI_STALE_DROP_US);
    assert_eq!(f.filter(note, 1000, 51_000), Some(note)); // age exactly 50_000
    assert_eq!(f.filter(note, 1000, 51_001), None); // age 50_001
    assert_eq!(f.dropped_count(), 1);
    assert_eq!(f.last_now_us(), Some(51_001));
    assert_eq!(
        f.filter(MidiMessage::Clock, 0, 51_001),
        Some(MidiMessage::Clock)
    );
    // Backwards clock does not regress high-water mark.
    assert_eq!(f.filter(note, 51_001, 1000), Some(note));
    assert_eq!(f.last_now_us(), Some(51_001));
    // Wrap-around timestamps accepted cleanly.
    let wrapped = u64::MAX - 10_000;
    let mut f2 = StaleMidiFilter::with_max_age_us(20_000);
    let ts = f2.filter_timestamped(note, wrapped, 5_000);
    assert_eq!(ts, Some((note, wrapped)));
    f2.reset();
    assert_eq!(f2.dropped_count(), 0);
    assert_eq!(f2.last_now_us(), None);
    assert_eq!(f2.last_emitted_ts_us(), None);
    Ok(())
}

fn byte_seed() -> u32 {
    0x1234_5679
}

#[test]
fn prodjlink_bpm_bounds_jump_flood_and_malformed_packets() -> Result<(), String> {
    assert_eq!(SYNC_GUARD_MIN_BPM_X100, 4_000);
    assert_eq!(SYNC_GUARD_MAX_BPM_X100, 22_000);
    assert_eq!(SYNC_GUARD_MAX_STEP_PERCENT, 15);

    // Guard initial BPM clamping and default lock state.
    let low = SyncGuard::new(0);
    assert_eq!(low.current_bpm_x100(), 4_000);
    assert!(low.is_stage_locked());
    assert!(low.is_sync_guard_enabled());
    let high = SyncGuard::new(25_000);
    assert_eq!(high.current_bpm_x100(), 22_000);
    assert_eq!(SyncGuard::new(12_000), SyncGuard::default());

    // 40.00 BPM minimum and 220.00 BPM maximum boundaries.
    let mut min_guard = SyncGuard::new(4_000);
    min_guard.set_stage_lock(false);
    assert_eq!(
        min_guard.evaluate_bpm(3_999),
        Err(SyncGuardError::BpmOutOfRange { bpm_x100: 3_999 })
    );
    assert_eq!(min_guard.evaluate_bpm(4_000), Ok(4_000));
    // +15% of 4000 = 600 -> 4600 accepted, 4601 rejected.
    assert_eq!(
        min_guard.evaluate_bpm(4_601),
        Err(SyncGuardError::BpmJumpRejected {
            current_bpm_x100: 4_000,
            incoming_bpm_x100: 4_601,
            delta_x100: 601,
        })
    );
    assert_eq!(min_guard.evaluate_bpm(4_600), Ok(4_600));
    // -15% boundary from 4000 is below min range so only jump test on higher bpm.
    let mut max_guard = SyncGuard::new(22_000);
    max_guard.set_stage_lock(false);
    assert_eq!(
        max_guard.evaluate_bpm(22_001),
        Err(SyncGuardError::BpmOutOfRange { bpm_x100: 22_001 })
    );
    assert_eq!(max_guard.evaluate_bpm(22_000), Ok(22_000));
    assert_eq!(
        max_guard.evaluate_bpm(0),
        Err(SyncGuardError::BpmOutOfRange { bpm_x100: 0 })
    );
    assert_eq!(
        max_guard.evaluate_bpm(PRO_DJ_LINK_UNKNOWN_BPM_X100),
        Err(SyncGuardError::BpmOutOfRange {
            bpm_x100: PRO_DJ_LINK_UNKNOWN_BPM_X100
        })
    );

    // Relative +/-15% jump guard at arbitrary tempo.
    let mut g = SyncGuard::new(12_000);
    g.set_stage_lock(false);
    assert_eq!(
        g.evaluate_bpm(13_801),
        Err(SyncGuardError::BpmJumpRejected {
            current_bpm_x100: 12_000,
            incoming_bpm_x100: 13_801,
            delta_x100: 1_801,
        })
    );
    assert_eq!(
        g.evaluate_bpm(10_199),
        Err(SyncGuardError::BpmJumpRejected {
            current_bpm_x100: 12_000,
            incoming_bpm_x100: 10_199,
            delta_x100: 1_801,
        })
    );
    assert_eq!(g.evaluate_bpm(13_800), Ok(13_800));
    assert_eq!(g.evaluate_bpm(11_730), Ok(11_730));
    // Disabled sync guard allows arbitrary non-zero/non-sentinel BPM.
    g.set_sync_guard_enabled(false);
    assert_eq!(g.evaluate_bpm(4_000), Ok(4_000));
    assert_eq!(g.evaluate_bpm(22_000), Ok(22_000));
    assert!(g.evaluate_bpm(0).is_err());
    // set_current_bpm_x100 validation with guard on/off.
    g.set_sync_guard_enabled(true);
    assert_eq!(
        g.set_current_bpm_x100(0),
        Err(SyncGuardError::BpmOutOfRange { bpm_x100: 0 })
    );
    assert_eq!(
        g.set_current_bpm_x100(PRO_DJ_LINK_UNKNOWN_BPM_X100),
        Err(SyncGuardError::BpmOutOfRange {
            bpm_x100: PRO_DJ_LINK_UNKNOWN_BPM_X100
        })
    );
    assert_eq!(
        g.set_current_bpm_x100(3_999),
        Err(SyncGuardError::BpmOutOfRange { bpm_x100: 3_999 })
    );
    assert_eq!(g.set_current_bpm_x100(12_000), Ok(()));
    assert_eq!(g.current_bpm_x100(), 12_000);
    assert_eq!(g.allow_transport_change(), Ok(()));
    g.set_stage_lock(true);
    assert_eq!(g.allow_transport_change(), Err(SyncGuardError::StageLocked));

    // Flood cap boundary: exactly 200 packets per 5 ms window accepted, 201st rejected.
    let mut flood = SyncGuard::new(12_000);
    let keepalive = ProDjLinkPacket::KeepAlive {
        device_num: 1,
        ip_v4: [169, 254, 16, 16],
        name: [0u8; 20],
    };
    let base = 1_000_000u64;
    for i in 0..PRO_DJ_LINK_FLOOD_MAX_PKTS {
        assert_eq!(
            flood.evaluate_packet(&keepalive, base + u64::from(i) * 20),
            Ok(None)
        );
    }
    assert_eq!(
        flood.evaluate_packet(&keepalive, base + 4_999),
        Err(SyncGuardError::FloodRateExceeded)
    );
    assert_eq!(flood.evaluate_packet_after_rate(&keepalive), Ok(None));
    assert_eq!(
        flood.evaluate_packet(&keepalive, base + PRO_DJ_LINK_FLOOD_WINDOW_US),
        Ok(None)
    );
    assert_eq!(
        flood.check_packet_rate(base + PRO_DJ_LINK_FLOOD_WINDOW_US + 10),
        Ok(())
    );

    // Under stage lock, KeepAlive allowed, Status rejected, Beat rejected.
    let mut locked = SyncGuard::new(12_000);
    let status = ProDjLinkPacket::Status {
        device_num: 2,
        playing: true,
        master: true,
        bpm_x100: 12_400,
        pitch_raw: PRO_DJ_LINK_NEUTRAL_PITCH,
        beat_number: None,
        beat_in_bar: None,
    };
    let beat = ProDjLinkPacket::Beat {
        device_num: 1,
        bpm_x100: 12_400,
        beat_in_bar: 1,
        next_beat_ms: 480,
        next_bar_ms: None,
    };
    assert_eq!(locked.evaluate_packet(&keepalive, 0), Ok(None));
    assert_eq!(
        locked.evaluate_packet(&status, 10),
        Err(SyncGuardError::StageLocked)
    );
    assert_eq!(
        locked.evaluate_packet(&beat, 20),
        Err(SyncGuardError::StageLocked)
    );

    // Encode/decode boundary packets at 40.00 and 220.00 BPM.
    for &(port, bpm) in &[
        (PRO_DJ_LINK_BEAT_PORT, 4_000u16),
        (PRO_DJ_LINK_BEAT_PORT, 22_000),
    ] {
        let mut buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
        assert_eq!(
            encode_beat_packet(&mut buf, 1, b"CDJ", bpm, 4, 0),
            Ok(PRO_DJ_LINK_BEAT_LEN)
        );
        assert_eq!(
            parse_packet(port, &buf),
            Ok(ProDjLinkPacket::Beat {
                device_num: 1,
                bpm_x100: bpm,
                beat_in_bar: 4,
                next_beat_ms: 0,
                next_bar_ms: Some(0),
            })
        );
    }
    let mut ka_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    assert_eq!(
        encode_keepalive_packet(&mut ka_buf, 255, [169, 254, 16, 16], b"X"),
        Ok(PRO_DJ_LINK_KEEPALIVE_LEN)
    );
    assert_eq!(&ka_buf[..PRO_DJ_LINK_MAGIC.len()], PRO_DJ_LINK_MAGIC);
    assert_eq!(
        parse_packet(
            PRO_DJ_LINK_KEEPALIVE_PORT,
            &ka_buf[..PRO_DJ_LINK_KEEPALIVE_LEN]
        ),
        Ok(ProDjLinkPacket::KeepAlive {
            device_num: 255,
            ip_v4: [169, 254, 16, 16],
            name: {
                let mut n = [0u8; 20];
                n[0] = b'X';
                n
            },
        })
    );
    let mut st_buf = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    for &(playing, master) in &[(false, false), (true, false), (false, true), (true, true)] {
        assert_eq!(
            encode_status_packet(&mut st_buf, 3, b"CDJ", playing, master, 12_345, 0x000F_FFFF),
            Ok(PRO_DJ_LINK_STATUS_MIN_LEN)
        );
        assert_eq!(
            parse_packet(PRO_DJ_LINK_STATUS_PORT, &st_buf),
            Ok(ProDjLinkPacket::Status {
                device_num: 3,
                playing,
                master,
                bpm_x100: 12_345,
                pitch_raw: 0x000F_FFFF,
                beat_number: None,
                beat_in_bar: None,
            })
        );
    }

    // Malformed packets: truncation at every length, oversized, wrong port, bad magic/subtype/fields.
    let mut beat_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    assert_eq!(
        encode_beat_packet(&mut beat_buf, 1, b"CDJ", 12_000, 1, 480),
        Ok(PRO_DJ_LINK_BEAT_LEN)
    );
    let cases: [(u16, usize, &[u8]); 3] = [
        (
            PRO_DJ_LINK_KEEPALIVE_PORT,
            PRO_DJ_LINK_KEEPALIVE_LEN,
            ka_buf.as_slice(),
        ),
        (
            PRO_DJ_LINK_BEAT_PORT,
            PRO_DJ_LINK_BEAT_LEN,
            beat_buf.as_slice(),
        ),
        (
            PRO_DJ_LINK_STATUS_PORT,
            PRO_DJ_LINK_STATUS_MIN_LEN,
            st_buf.as_slice(),
        ),
    ];
    for (port, min_len, source_buf) in cases {
        for len in 0..min_len {
            assert_eq!(
                parse_packet(port, &source_buf[..len]),
                Err(ProDjLinkError::PacketTooShort {
                    actual: len,
                    min: min_len,
                })
            );
        }
    }
    let oversized = [0u8; PRO_DJ_LINK_MAX_PACKET_LEN + 1];
    assert_eq!(
        parse_packet(PRO_DJ_LINK_BEAT_PORT, &oversized),
        Err(ProDjLinkError::PacketTooLarge {
            actual: PRO_DJ_LINK_MAX_PACKET_LEN + 1,
            max: PRO_DJ_LINK_MAX_PACKET_LEN,
        })
    );
    assert_eq!(
        parse_packet(1234, &ka_buf),
        Err(ProDjLinkError::UnsupportedPort(1234))
    );
    let mut bad = st_buf;
    bad[0] ^= 0xFF;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &bad),
        Err(ProDjLinkError::InvalidMagic)
    );
    let mut bad_dev = st_buf;
    bad_dev[0x21] = 0;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &bad_dev),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );
    let mut bad_sub = st_buf;
    bad_sub[0x0A] = 0xFF;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &bad_sub),
        Err(ProDjLinkError::UnexpectedSubtype {
            expected: sp16_core::PRO_DJ_LINK_SUBTYPE_STATUS,
            actual: 0xFF,
        })
    );
    Ok(())
}

#[test]
fn hardware_dac7811_touchstrip_and_lamp_frame_clamping() -> Result<(), String> {
    assert_eq!(SPI_LED_RGB_MAX, 74);
    assert_eq!((SPI_DIMMER_MIN, SPI_DIMMER_MAX), (1, 4));
    assert_eq!((DAC7811_MIN_CODE, DAC7811_MAX_CODE), (4, 3276));
    assert_eq!(DAC7811_CTRL_LOAD, 0x1000);

    // LedLevel bounds.
    assert_eq!(LedLevel::OFF.get(), 0);
    assert_eq!(LedLevel::MAX.get(), 74);
    assert_eq!(LedLevel::new(0).map(LedLevel::get), Some(0));
    assert_eq!(LedLevel::new(74).map(LedLevel::get), Some(74));
    assert_eq!(LedLevel::new(75), None);
    assert_eq!(LedLevel::clamped(255).get(), 74);
    assert_eq!(LedLevel::clamped(33).get(), 33);

    // DimLevel bounds.
    assert_eq!(DimLevel::MIN.get(), 1);
    assert_eq!(DimLevel::MAX.get(), 4);
    assert_eq!(DimLevel::default(), DimLevel::MAX);
    for d in 1..=4u8 {
        assert_eq!(DimLevel::new(d).map(DimLevel::get), Some(d));
    }
    assert_eq!(DimLevel::new(0), None);
    assert_eq!(DimLevel::new(5), None);
    assert_eq!(DimLevel::clamped(0).get(), 1);
    assert_eq!(DimLevel::clamped(9).get(), 4);
    assert_eq!(DimLevel::clamped(3).get(), 3);

    // DAC7811 LUT/code clamping and MSB-first 0x1000 | code wire word.
    assert_eq!(Dac7811Code::MIN.get(), 4);
    assert_eq!(Dac7811Code::MAX.get(), 3276);
    assert_eq!(Dac7811Code::default(), Dac7811Code::MIN);
    assert_eq!(Dac7811Code::new(3), None);
    assert_eq!(Dac7811Code::new(3277), None);
    assert_eq!(Dac7811Code::new(4).map(Dac7811Code::get), Some(4));
    assert_eq!(Dac7811Code::new(3276).map(Dac7811Code::get), Some(3276));
    assert_eq!(Dac7811Code::clamped(0).get(), 4);
    assert_eq!(Dac7811Code::clamped(65535).get(), 3276);
    assert_eq!(Dac7811Code::clamped(1638).get(), 1638);
    assert_eq!(Dac7811Code::MIN.to_be_wire(), (0x1000u16 | 4).to_be_bytes());
    assert_eq!(Dac7811Code::MAX.to_be_wire(), [0x1C, 0xCC]);
    for raw in [0u16, 1, 3, 4, 100, 1638, 3276, 3277, 65535] {
        let code = Dac7811Code::clamped(raw);
        let wire = code.to_be_wire();
        assert_eq!(u16::from_be_bytes(wire) & 0xF000, 0x1000);
        assert_eq!(u16::from_be_bytes(wire) & 0x0FFF, code.get());
    }

    // Touch-strip / mono LED LampFrame helpers and full TX conversion.
    let mut lamp = LampFrame::new();
    assert_eq!(lamp, LampFrame::default());
    assert_eq!(lamp.pads_rgb, [[0u8; 3]; 16]);
    assert_eq!(lamp.step_rgb, [[0u8; 3]; 16]);
    assert_eq!(lamp.mono_leds, [0u8; 5]);
    assert_eq!(lamp.dim_flags, [0u8; 3]);
    assert_eq!(lamp.dimmer, SPI_DIMMER_MAX);
    assert!(!lamp.hard_mute);
    assert!(!lamp.standby_req);

    lamp.set_strip_leds(0b1010_0101);
    lamp.set_bar_leds(0b0011, 0b1100);
    assert_eq!(lamp.mono_leds[1], 0b1010_0101);
    assert_eq!(lamp.mono_leds[0], 0b0011_1100);
    lamp.set_mono_bit(2, 6, true);
    lamp.set_mono_bit(2, 6, false);
    lamp.set_mono_bit(2, 1, true);
    lamp.set_mono_bit(5, 0, true); // invalid byte idx ignored
    lamp.set_mono_bit(0, 8, true); // invalid bit ignored
    assert_eq!(lamp.mono_leds[2], 0b0000_0010);
    lamp.set_dim_bit(0, 4, true);
    lamp.set_dim_bit(0, 4, false);
    lamp.set_dim_bit(1, 3, true);
    lamp.set_dim_bit(3, 0, true); // invalid dim idx ignored
    lamp.set_dim_bit(0, 8, true); // invalid bit ignored
    assert_eq!(lamp.dim_flags[1], 1 << 3);

    // Oversized RGB and dimmer are clamped in place and on TX seal.
    lamp.pads_rgb[0] = [255, 100, 74];
    lamp.step_rgb[15] = [75, 0, 200];
    lamp.dimmer = 255;
    lamp.hard_mute = true;
    lamp.standby_req = true;
    lamp.clamp_in_place();
    assert_eq!(lamp.pads_rgb[0], [74, 74, 74]);
    assert_eq!(lamp.step_rgb[15], [74, 0, 74]);
    assert_eq!(lamp.dimmer, SPI_DIMMER_MAX);

    let tx = PanelTxFrame::from_lamp_frame(&lamp);
    assert_eq!(
        tx.mono_leds(),
        [
            lamp.mono_leds[0],
            lamp.mono_leds[1],
            lamp.mono_leds[2],
            0,
            0
        ]
    );
    assert_eq!(tx.dim_flags(), lamp.dim_flags);
    let sealed = tx.seal();
    assert_eq!(&sealed[46..=48], &[74, 0, 74]); // pre-clamp TX seal clamps <=74
    assert_eq!(&sealed[49..=51], &[74, 74, 74]);
    assert_eq!(sealed[98], 0b1010_0101);
    assert_eq!(sealed[102], 1);
    assert_eq!(sealed[103], 1);
    assert_eq!(sealed[110], SPI_DIMMER_MAX);
    assert_eq!(sealed[119], 0xAA);
    assert_eq!(
        u16::from_le_bytes([sealed[124], sealed[125]]),
        crc16_x25(&sealed[..PANEL_CRC_LEN])
    );
    // LampFrame setter edge bounds and touch strip mask persistence through TX.
    let mut lamp2 = LampFrame::new();
    lamp2.set_strip_leds(0xA5);
    lamp2.set_bar_leds(0x0F, 0x0F);
    lamp2.dimmer = 2;
    let sealed2 = PanelTxFrame::from_lamp_frame(&lamp2).seal();
    assert_eq!(sealed2[98], 0xA5);
    assert_eq!(sealed2[97], 0xFF);
    Ok(())
}

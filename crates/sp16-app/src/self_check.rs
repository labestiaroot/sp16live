use std::f32::consts::TAU;
use std::sync::Arc;

use sp16_audio::{
    run_dsp_neon_self_check, AudioEngine, CodecGroup, RecordingCodecBackend, RtCommand,
    RED_09_TEARDOWN_ORDER, TRIPLE_SSI_OPEN_ORDER,
};
use sp16_core::{
    crc16_x25 as core_crc16_x25, modifier, unswab32_rx, validate_gesture_rules,
    validate_no_home_timers, BudgetPool, ControlId, Dac7811Code, Dsx1128Debouncer, FocusContext,
    GestureTrigger, InputRouter, LampFrame, MemoryBudget, PadMode, PanelRxError, PanelRxFrame,
    PanelTxFrame, PowerKeyDebouncer, PowerKeyEvent, RackId, RackLayer, RawTouchSample, RtFocusWord,
    ScreenId, SurfaceAction, TouchCalError, TouchCalibration, TouchEvent, TrackId, GESTURE_RULES,
    MIB, MIN_CAL_DET, PANEL_CRC_LEN, PANEL_FRAME_LEN, PANEL_RX_HEADER, SPI_LED_RGB_MAX,
    TX_HARD_MUTE_FRAME, TX_HARD_MUTE_FRAME_SWAB32,
};
use sp16_hal_sys::{
    ad7147_decode_pos, ad7147_encode_read, ad7147_encode_write, ad7147_is_forbidden_ioctl,
    alsa_teardown_order, backlight_step_to_pwm, backlight_step_to_sysfs_value, clamp_dimmer,
    clamp_led_rgb, crash_guard_build_hard_mute_frame, crash_guard_format_summary,
    crc16_x25 as hal_crc16_x25, dac7811_encode_be, dac7811_encode_word_and_be, dac7811_lut_code,
    dac7811_slew_step, gpio_line_is_forbidden, gpio_sel_dsf_thru_allowed_value,
    is_forbidden_device_path, is_safe_rt_sleep_us, is_valid_backlight_path, is_valid_next_target,
    swab32_inplace, validate_device_path,
};
use sp16_model::{
    AlsaBufferFrames, AppModel, Command, HeaderTelemetryMode, PlatformConfig, UtilityTab,
};
use sp16_render::{
    crc32_chunk, DamageTracker, HeadlessRenderer, RendererBackend, SoftwareRasterizer,
    PNG_SIGNATURE,
};
use sp16_ui::{view, SCREEN_H, SCREEN_W};

use crate::lifecycle::{build_clean_exit_frame, EXPECTED_RED_09_TEARDOWN_ORDER};

pub const SELF_CHECK_COUNT: usize = 12;

fn verify_zero_flash_and_backlight_guards() -> Result<(), &'static str> {
    let forbidden = [
        "",
        "/dev/mtd0",
        "/dev/mtdblock0",
        "/dev/./mtd0",
        "/dev/ubi0",
        "/dev/ubi_ctrl",
        "/dev/mmcblk0",
        "/dev/mmcblk0p1",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "boot0",
        "boot1",
        "rpmb",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/watchdog",                             // safety-guard-literal
        "/dev/watchdog0",                            // safety-guard-literal
        "/sys/class/backlight/backlight/brightness", // safety-guard-literal
        "/dev/mem",
        "/dev/kmem",
        "/dev/port",
        "/dev/gpiodrv", // safety-guard-literal
    ];
    for path in forbidden {
        if !is_forbidden_device_path(path) {
            return Err("ZERO-FLASH / INV-MS-BL / INV-MS-WDG guard failed to block forbidden path");
        }
    }

    let allowed = [
        "/dev/spidev0.1",
        "/dev/subucom_spi0.1",
        "/dev/spidev2.0",
        "/dev/spidev4.0",
        "/dev/dri/card0",
        "/sys/class/backlight/pwm-backlight.1/brightness",
    ];
    for path in allowed {
        if is_forbidden_device_path(path) || validate_device_path(path).is_err() {
            return Err("hardware guard blocked canonical Linux 6.12 device path");
        }
    }

    if !is_valid_backlight_path("/sys/class/backlight/pwm-backlight.1/brightness")
        || !is_valid_backlight_path("/sys/class/backlight/pwm-backlight/brightness")
        || is_valid_backlight_path("/sys/class/backlight/backlight/brightness") // safety-guard-literal
        || is_valid_backlight_path("/sys/class/backlight/pwm-backlight.1/../backlight/brightness")
    {
        return Err("INV-MS-BL backlight path validator mismatch");
    }

    let expected_pwm = [0x13u8, 0x13, 0x2C, 0x5B, 0x9E, 0xF8, 0xF8];
    for (step, &want) in expected_pwm.iter().enumerate() {
        if backlight_step_to_pwm(step as u8) != want {
            return Err("backlight_step_to_pwm calibrated LUT mismatch");
        }
    }

    // Mainline 6.12 adaptive sysfs backlight scaling (INV-MS-BL):
    // - newkernel DT table (max_brightness=5): steps 1..=5 map 1:1 to 1..=5.
    // - raw 0..255 PWM scale (max_brightness=255): steps 1..=5 map to {0x13, 0x2c, 0x5b, 0x9e, 0xf8}.
    let expected_255 = [0x13u8, 0x2C, 0x5B, 0x9E, 0xF8];
    for (idx, &want_255) in expected_255.iter().enumerate() {
        let step = (idx + 1) as u8;
        if backlight_step_to_sysfs_value(step, 5) != step {
            return Err("backlight_step_to_sysfs_value(1..=5, 5) INV-MS-BL mismatch");
        }
        if backlight_step_to_sysfs_value(step, 255) != want_255 {
            return Err("backlight_step_to_sysfs_value(1..=5, 255) INV-MS-BL mismatch");
        }
    }
    if backlight_step_to_sysfs_value(0, 5) != 1
        || backlight_step_to_sysfs_value(6, 5) != 5
        || backlight_step_to_sysfs_value(3, 0) != 0
    {
        return Err("backlight_step_to_sysfs_value boundary clamp mismatch");
    }

    // SP16_WDOG_CPU_SILENT bounded RT sleep window [500, 10_000] us.
    if !is_safe_rt_sleep_us(3_000)
        || !is_safe_rt_sleep_us(500)
        || !is_safe_rt_sleep_us(10_000)
        || is_safe_rt_sleep_us(0)
        || is_safe_rt_sleep_us(499)
        || is_safe_rt_sleep_us(10_001)
    {
        return Err("is_safe_rt_sleep_us SP16_WDOG_CPU_SILENT window mismatch");
    }

    Ok(())
}

fn verify_gpio_h05_and_err11() -> Result<(), &'static str> {
    if !gpio_line_is_forbidden(None, 93)
        || !gpio_line_is_forbidden(Some("GPIO3_IO29"), -1)
        || !gpio_line_is_forbidden(Some("SABRESD_POWER_OFF"), -1)
        || !gpio_line_is_forbidden(Some("sabresd_power_off"), 0)
    {
        return Err("H-05 failed to block GPIO3_IO29 / pin 93 / SABRESD_POWER_OFF");
    }

    if gpio_line_is_forbidden(Some("SEL_xDSF_THRU"), 133)
        || gpio_line_is_forbidden(Some("LMT_xOFF_ON"), 134)
        || gpio_line_is_forbidden(Some("MIDI_PASS"), 5)
    {
        return Err("H-05 falsely blocked permitted GPIO_V2 named line");
    }

    if !gpio_sel_dsf_thru_allowed_value(0)
        || gpio_sel_dsf_thru_allowed_value(1)
        || gpio_sel_dsf_thru_allowed_value(255)
    {
        return Err("ERR-11 SEL_xDSF_THRU value guard mismatch");
    }

    Ok(())
}

fn verify_dac7811_and_ad7147() -> Result<(), &'static str> {
    if dac7811_lut_code(0) != 4
        || dac7811_lut_code(56) != 4
        || dac7811_lut_code(1023) != 3276
        || dac7811_lut_code(2048) != 3276
    {
        return Err("DAC7811 LUT endpoint mismatch");
    }
    let mut prev = 0u16;
    for raw in 0u16..=1023 {
        let cur = dac7811_lut_code(raw);
        if !(4..=3276).contains(&cur) || cur < prev {
            return Err("DAC7811 LUT monotonicity or range violation");
        }
        prev = cur;
    }
    let mid = dac7811_lut_code(540);
    if !(51..300).contains(&mid) {
        return Err("DAC7811 LUT exponential curve check failed");
    }

    let s_fast = dac7811_slew_step(4.0, 3276.0, 3.0, 1.0);
    let s_min = dac7811_slew_step(4.0, 3276.0, 3.0, 50.0);
    if (s_fast - s_min).abs() > 1e-4 {
        return Err("DAC7811 slew failed to enforce 50 ms minimum");
    }
    if dac7811_slew_step(f32::NAN, 500.0, 50.0, 50.0) != 500.0
        || dac7811_slew_step(100.0, f32::INFINITY, 50.0, 50.0) != 100.0
        || dac7811_slew_step(0.0, 5000.0, 50.0, 50.0) != 3276.0
    {
        return Err("DAC7811 slew non-finite or clamp check failed");
    }

    let core_dac = Dac7811Code::clamped(1000).to_be_wire();
    let hal_dac = dac7811_encode_be(1000);
    if core_dac != hal_dac
        || hal_dac != [0x13, 0xE8]
        || dac7811_encode_word_and_be(0) != (0x1004, [0x10, 0x04])
        || dac7811_encode_word_and_be(4095) != (0x1CCC, [0x1C, 0xCC])
    {
        return Err("DAC7811 big-endian wire encoding mismatch");
    }

    if ad7147_encode_write(0x0005, 0xABCD) != 0xE005_ABCD
        || ad7147_encode_read(0x000B) != 0xE40B_0000
    {
        return Err("AD7147 single-reg CS frame encoding mismatch");
    }

    let forbidden_cdc_reset = 0x4001_7000u32 | 0x6u32;
    if !ad7147_is_forbidden_ioctl(forbidden_cdc_reset)
        || ad7147_is_forbidden_ioctl(forbidden_cdc_reset - 1)
    {
        return Err("AD7147 CDC-SPI-32 forbidden ioctl guard mismatch");
    }

    if ad7147_decode_pos(0x00, 0x80) != (0x7F, true)
        || ad7147_decode_pos(0x7F, 0x00) != (0x00, false)
    {
        return Err("AD7147 touch-strip position decoder mismatch");
    }

    Ok(())
}

fn verify_red09_boot_contract_and_crash_guard() -> Result<(), &'static str> {
    if alsa_teardown_order() != EXPECTED_RED_09_TEARDOWN_ORDER {
        return Err("RED-09 slave-first ALSA teardown order mismatch");
    }

    // Exercise live CodecGroup structural Drop order (ak4452,1c -> 1p -> 0c -> 0p -> ak4458,0p).
    let codec_backend = RecordingCodecBackend::new();
    {
        let Ok(_group) = CodecGroup::open(Arc::clone(&codec_backend), 64) else {
            return Err("CodecGroup failed to open Triple-SSI ALSA streams");
        };
        if codec_backend.opened_sequence().as_slice() != TRIPLE_SSI_OPEN_ORDER.as_slice() {
            return Err("CodecGroup master-first open sequence mismatch");
        }
    }
    let closed_seq = codec_backend.closed_sequence();
    if closed_seq.as_slice() != RED_09_TEARDOWN_ORDER.as_slice()
        || closed_seq.as_slice() != EXPECTED_RED_09_TEARDOWN_ORDER.as_slice()
    {
        return Err("CodecGroup RED-09 slave-first close order mismatch");
    }

    if !is_valid_next_target("menu")
        || !is_valid_next_target("poweroff")
        || !is_valid_next_target("sp16live")
        || is_valid_next_target("")
        || is_valid_next_target("../menu")
        || is_valid_next_target("MENU")
        || is_valid_next_target("menu/sub")
    {
        return Err("BOOT-CONTRACT v0.2 /run/sp16-next validator mismatch");
    }

    let (menu_tx, _menu_swab, _menu_crc) = build_clean_exit_frame("menu")?;
    let (poff_tx, _poff_swab, _poff_crc) = build_clean_exit_frame("poweroff")?;
    if menu_tx[102] != 1 || menu_tx[103] != 0 || poff_tx[102] != 1 || poff_tx[103] != 1 {
        return Err("BOOT-CONTRACT v0.2 menu/poweroff TX[102..103] mismatch");
    }

    let hal_plain = crash_guard_build_hard_mute_frame(false);
    if hal_plain != TX_HARD_MUTE_FRAME {
        return Err("CrashGuard hard-mute frame diverges from sp16-core .rodata frame");
    }
    let mut hal_swab = crash_guard_build_hard_mute_frame(true);
    let mut core_swab_bytes = [0u8; PANEL_FRAME_LEN];
    for (idx, word) in TX_HARD_MUTE_FRAME_SWAB32.iter().enumerate() {
        let base = idx * 4;
        core_swab_bytes[base..base + 4].copy_from_slice(&word.to_le_bytes());
    }
    if hal_swab == hal_plain || hal_swab != core_swab_bytes {
        return Err("CrashGuard swab32 frame diverges from sp16-core TX_HARD_MUTE_FRAME_SWAB32");
    }
    swab32_inplace(&mut hal_swab);
    if hal_swab != hal_plain || unswab32_rx(&TX_HARD_MUTE_FRAME_SWAB32) != hal_plain {
        return Err("CrashGuard swab32 inverse round-trip mismatch");
    }

    let mut summary_buf = [0u8; 256];
    let summary_len =
        crash_guard_format_summary(11, 3, 0x0123_4567_89ab_cdef, 1_048_576, &mut summary_buf);
    if summary_len == 0
        || summary_len > 512
        || core::str::from_utf8(&summary_buf[..summary_len])
            != Ok("SP16_CRASH sig=11 phase=3 clap=0x0123456789abcdef budget=1048576\n")
    {
        return Err("CrashGuard zero-heap summary formatter mismatch");
    }

    Ok(())
}

fn make_rx_frame(power_pressed: bool, hard_mute_echo: bool) -> [u8; PANEL_FRAME_LEN] {
    let mut raw = [0u8; PANEL_FRAME_LEN];
    raw[0] = PANEL_RX_HEADER;
    raw[1] = 0xFF;
    raw[2] = 0xFF;
    raw[3] = 0xFF;
    raw[4] = 0xFF;
    raw[5] = if power_pressed { !0x10u8 } else { 0xFF };
    raw[62] = u8::from(hard_mute_echo);
    let crc = core_crc16_x25(&raw[..PANEL_CRC_LEN]);
    raw[124..=125].copy_from_slice(&crc.to_le_bytes());
    raw
}

fn verify_panel_framing_and_power_debounce() -> Result<(), &'static str> {
    if clamp_led_rgb(255) != 74 || clamp_led_rgb(-1) != 0 {
        return Err("LED RGB clamp invariant mismatch");
    }
    if clamp_dimmer(0) != 1 || clamp_dimmer(10) != 4 {
        return Err("panel dimmer clamp invariant mismatch");
    }
    if core_crc16_x25(b"123456789") != 0x906E || hal_crc16_x25(b"123456789") != 0x906E {
        return Err("CRC-16/X-25 check vector mismatch");
    }

    let mut lamp = LampFrame::new();
    lamp.pads_rgb[0] = [255, 128, 74];
    lamp.step_rgb[15] = [99, 80, 12];
    lamp.dimmer = 0;
    lamp.hard_mute = false;
    lamp.standby_req = false;

    let tx = PanelTxFrame::from_lamp_frame(&lamp);
    let sealed = tx.seal();
    if sealed[0] != 0x02 || sealed[110] != 1 || sealed[119] != 0xAA {
        return Err("PanelTxFrame fixed header/dimmer/sync mismatch");
    }
    for &led in &sealed[1..=96] {
        if led > SPI_LED_RGB_MAX {
            return Err("PanelTxFrame exceeded 74 RGB LED ceiling");
        }
    }
    let expected_crc = hal_crc16_x25(&sealed[..124]);
    if u16::from_le_bytes([sealed[124], sealed[125]]) != expected_crc {
        return Err("PanelTxFrame CRC-16/X-25 mismatch");
    }
    if unswab32_rx(&tx.seal_swab32()) != sealed {
        return Err("PanelTxFrame swab32 round-trip mismatch");
    }

    lamp.clamp_in_place();
    if lamp.pads_rgb[0] != [74, 74, 74] || lamp.dimmer != 1 {
        return Err("LampFrame clamp_in_place invariant mismatch");
    }

    // Verify RX[5] bit 4 active-LOW power switch is strictly independent of RX[62] HardMute echo.
    let idle_raw = make_rx_frame(false, true);
    let pressed_raw = make_rx_frame(true, false);
    let Ok(idle_rx) = PanelRxFrame::parse(&idle_raw) else {
        return Err("PanelRxFrame rejected valid idle RX frame");
    };
    let Ok(pressed_rx) = PanelRxFrame::parse(&pressed_raw) else {
        return Err("PanelRxFrame rejected valid pressed RX frame");
    };
    if idle_rx.power_pressed() || !idle_rx.hard_mute_echo() || !pressed_rx.power_pressed() {
        return Err("PanelRxFrame POWER RX[5] bit 4 / RX[62] separation failed");
    }

    let mut bad_crc = pressed_raw;
    bad_crc[10] ^= 0x01;
    if !matches!(
        PanelRxFrame::parse(&bad_crc),
        Err(PanelRxError::CrcMismatch { .. })
    ) {
        return Err("PanelRxFrame failed to reject corrupted CRC");
    }

    let mut db = PowerKeyDebouncer::new();
    if db.update_3ms(&pressed_rx) != PowerKeyEvent::None || db.idle_observed() {
        return Err("PowerKeyDebouncer triggered before idle observed");
    }
    if db.update_3ms(&idle_rx) != PowerKeyEvent::None || !db.idle_observed() {
        return Err("PowerKeyDebouncer failed to observe idle");
    }
    for _ in 0..16 {
        if db.update_3ms(&pressed_rx) != PowerKeyEvent::None {
            return Err("PowerKeyDebouncer triggered below 17-frame threshold");
        }
    }
    if db.update_3ms(&pressed_rx) != PowerKeyEvent::DebouncedPress {
        return Err("PowerKeyDebouncer failed to confirm press on 17th frame");
    }
    for _ in 17..499 {
        if db.update_3ms(&pressed_rx) != PowerKeyEvent::None {
            return Err("PowerKeyDebouncer emitted PowerSheet before 1500 ms");
        }
    }
    if db.update_3ms(&pressed_rx) != PowerKeyEvent::PowerSheetRequested {
        return Err("PowerKeyDebouncer failed to emit PowerSheetRequested at 1500 ms");
    }

    Ok(())
}

fn verify_touch_calibration_and_debouncer() -> Result<(), &'static str> {
    let targets = [
        (40.0, 40.0),
        (760.0, 40.0),
        (760.0, 440.0),
        (40.0, 440.0),
        (400.0, 240.0),
    ];
    let valid_raw = [
        RawTouchSample::new(930, 95),
        RawTouchSample::new(82, 95),
        RawTouchSample::new(82, 875),
        RawTouchSample::new(930, 875),
        RawTouchSample::new(506, 485),
    ];

    let Ok(cal) = TouchCalibration::solve_5_point(targets, valid_raw) else {
        return Err("DSX1128 5-point affine solver rejected valid samples");
    };
    if cal.determinant().abs() < MIN_CAL_DET {
        return Err("DSX1128 solved calibration determinant below MIN_CAL_DET");
    }
    for (idx, &raw) in valid_raw.iter().enumerate() {
        let mapped = cal.map(raw);
        let (tx, ty) = (targets[idx].0 as u16, targets[idx].1 as u16);
        if mapped.x.abs_diff(tx) > 2 || mapped.y.abs_diff(ty) > 2 {
            return Err("DSX1128 solved calibration exceeded 2 px accuracy check");
        }
    }

    let collinear_raw = [
        RawTouchSample::new(100, 100),
        RawTouchSample::new(250, 250),
        RawTouchSample::new(400, 400),
        RawTouchSample::new(550, 550),
        RawTouchSample::new(700, 700),
    ];
    if TouchCalibration::solve_5_point(targets, collinear_raw) != Err(TouchCalError::SingularMatrix)
    {
        return Err("DSX1128 solver failed to reject singular collinear samples");
    }

    let mut debouncer = Dsx1128Debouncer::new(cal);
    for _ in 0..3 {
        if debouncer.process(RawTouchSample::new(506, 485)) != TouchEvent::None {
            return Err("DSX1128 debouncer emitted Down before 4 steady samples");
        }
    }
    if !matches!(
        debouncer.process(RawTouchSample::new(506, 485)),
        TouchEvent::Down(_)
    ) {
        return Err("DSX1128 debouncer failed to emit Down on 4th steady sample");
    }
    if debouncer.process(RawTouchSample::new(900, 100)) != TouchEvent::None {
        return Err("DSX1128 debouncer failed to reject > JUMP_MAX spike");
    }

    Ok(())
}

fn verify_input_router() -> Result<(), &'static str> {
    if !validate_gesture_rules(GESTURE_RULES) || !validate_no_home_timers(GESTURE_RULES) {
        return Err("GESTURE_RULES failed INV-V3-03 or INV-V3-04 validation");
    }
    let router = InputRouter::new();
    let mode = PadMode::TrackTrigger;
    if router.resolve(
        ControlId::HomeBtn,
        GestureTrigger::Tap,
        modifier::NONE,
        mode,
    ) != Some(SurfaceAction::OpenScreen(ScreenId::Home))
        || router.resolve(
            ControlId::HomeBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            mode,
        ) != Some(SurfaceAction::OpenScreen(ScreenId::Utility))
        || router
            .resolve(
                ControlId::HomeBtn,
                GestureTrigger::DoubleTap,
                modifier::NONE,
                mode,
            )
            .is_some()
        || router
            .resolve(
                ControlId::HomeBtn,
                GestureTrigger::LongPressMs(500),
                modifier::NONE,
                mode,
            )
            .is_some()
    {
        return Err("InputRouter HOME binding violated INV-V3-04");
    }

    if router
        .resolve(
            ControlId::HomeBtn,
            GestureTrigger::Tap,
            modifier::SHIFT | modifier::FUNC,
            mode,
        )
        .is_some()
        || router
            .resolve(
                ControlId::UndoBtn,
                GestureTrigger::Tap,
                modifier::SHIFT | modifier::TRACK,
                mode,
            )
            .is_some()
    {
        return Err("InputRouter failed to reject multi-modifier chord (INV-V3-03)");
    }

    Ok(())
}

fn verify_platform_config_cbor() -> Result<(), &'static str> {
    let custom = PlatformConfig {
        backlight_level: 3,
        led_dimmer: 2,
        touch_calibration: TouchCalibration::factory_default(),
        buffer_frames: AlsaBufferFrames::F128,
        analog_limiter: true,
        midi_pass: true,
        header_telemetry: HeaderTelemetryMode::Cpu,
    };
    if custom.backlight_pwm() != backlight_step_to_pwm(custom.backlight_level) {
        return Err("PlatformConfig backlight PWM diverges from sp16-hal-sys");
    }

    let Ok(bytes) = custom.to_cbor_bytes() else {
        return Err("PlatformConfig CBOR v2 encoding failed");
    };
    let Ok(decoded) = PlatformConfig::from_cbor_bytes(&bytes) else {
        return Err("PlatformConfig CBOR v2 decoding failed");
    };
    if decoded != custom {
        return Err("PlatformConfig CBOR v2 round-trip mismatch");
    }

    let mut trailing = bytes;
    trailing.push(0x00);
    if PlatformConfig::from_cbor_bytes(&trailing).is_ok() {
        return Err("PlatformConfig failed to reject trailing CBOR bytes");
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

fn verify_png_800x480(bytes: &[u8]) -> Result<(), &'static str> {
    if bytes.len() < 45 {
        return Err("encoded PNG too short");
    }
    if &bytes[0..8] != PNG_SIGNATURE.as_slice() {
        return Err("encoded PNG missing signature");
    }
    if &bytes[12..16] != b"IHDR" {
        return Err("encoded PNG missing IHDR");
    }
    let ihdr_data = &bytes[16..29];
    let stored_crc = u32::from_be_bytes([bytes[29], bytes[30], bytes[31], bytes[32]]);
    if crc32_chunk(b"IHDR", ihdr_data) != stored_crc {
        return Err("encoded PNG IHDR CRC-32 mismatch");
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w != u32::from(SCREEN_W) || h != u32::from(SCREEN_H) || bytes[24] != 8 || bytes[25] != 6 {
        return Err("encoded PNG IHDR geometry/format mismatch");
    }
    if &bytes[bytes.len() - 8..bytes.len() - 4] != b"IEND" {
        return Err("encoded PNG missing IEND trailer");
    }
    Ok(())
}

fn render_screen_png(model: &AppModel) -> Result<Vec<u8>, &'static str> {
    let plan = view(&model.snapshot());
    let mut tracker = DamageTracker::new();
    tracker.mark_full_screen();

    let mut headless = HeadlessRenderer::new();
    if headless.submit(&plan, tracker.rects()).is_err() {
        return Err("HeadlessRenderer rejected valid RenderPlan");
    }

    let mut rast = SoftwareRasterizer::new();
    if rast.submit(&plan, tracker.rects()).is_err() {
        return Err("SoftwareRasterizer rejected valid RenderPlan");
    }

    let Ok(png) = rast.to_png() else {
        return Err("SoftwareRasterizer failed to encode 800x480 PNG");
    };
    verify_png_800x480(&png)?;
    Ok(png)
}

fn verify_ui_render_pipeline() -> Result<(), &'static str> {
    let mut model = AppModel::new();
    model.dispatch(Command::TogglePlay);
    let home_png = render_screen_png(&model)?;

    model.dispatch(Command::SetScreen(ScreenId::Utility));
    model.dispatch(Command::SetUtilityTab(UtilityTab::TouchCal));
    let utility_png = render_screen_png(&model)?;

    model.dispatch(Command::StartTouchCal);
    let touch_cal_png = render_screen_png(&model)?;

    if home_png == utility_png || home_png == touch_cal_png || utility_png == touch_cal_png {
        return Err("SoftwareRasterizer produced identical PNGs across Home/Utility/TouchCal");
    }

    Ok(())
}

fn is_strictly_finite_normal_or_zero(sample: f32) -> bool {
    let bits = sample.to_bits();
    let exp = bits & 0x7F80_0000;
    if exp == 0x7F80_0000 {
        return false; // NaN or Inf
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false; // subnormal
    }
    true
}

fn verify_dsp_neon_and_audio_engine_m1() -> Result<(), &'static str> {
    if !run_dsp_neon_self_check() {
        return Err("sp16-neon NaN-clamp / DSF / sequencer self-check failed");
    }

    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    let mut tone = [0.0f32; 512];
    for (i, slot) in tone.iter_mut().enumerate() {
        *slot = 0.65 * (TAU * 440.0 * (i as f32) / 44_100.0).sin();
    }
    if engine.load_track_sample_mono(r0, t0, &tone).is_err() {
        return Err("AudioEngine failed to load M1 self-check tone sample");
    }
    if engine
        .push_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 120,
            pitch_semitones: 0,
            sample_offset: 0,
        })
        .is_err()
    {
        return Err("AudioEngine failed to enqueue M1 TriggerTrack command");
    }

    let out = engine.process_block();
    if out.main_l.len() != 64 || out.main_r.len() != 64 {
        return Err("AudioEngine M1 RT block frame length != 64");
    }

    let mut peak_l = 0.0f32;
    let mut peak_r = 0.0f32;
    for &s in &out.main_l {
        if !is_strictly_finite_normal_or_zero(s) {
            return Err("AudioEngine M1 main_l produced non-finite or subnormal output");
        }
        peak_l = peak_l.max(s.abs());
    }
    for &s in &out.main_r {
        if !is_strictly_finite_normal_or_zero(s) {
            return Err("AudioEngine M1 main_r produced non-finite or subnormal output");
        }
        peak_r = peak_r.max(s.abs());
    }
    for &s in out.cue_l.iter().chain(out.cue_r.iter()) {
        if !is_strictly_finite_normal_or_zero(s) {
            return Err("AudioEngine M1 cue produced non-finite or subnormal output");
        }
    }
    for ch in &out.tdm {
        for &s in ch {
            if !is_strictly_finite_normal_or_zero(s) {
                return Err("AudioEngine M1 TDM channel produced non-finite or subnormal output");
            }
        }
    }
    if peak_l <= 0.05 || peak_r <= 0.05 || peak_l > 1.0 || peak_r > 1.0 {
        return Err("AudioEngine M1 64-frame RT block amplitude out of expected (0.05, 1.0] range");
    }

    Ok(())
}

pub fn run_self_check() -> Result<(), &'static str> {
    verify_zero_flash_and_backlight_guards()?;
    verify_gpio_h05_and_err11()?;
    verify_dac7811_and_ad7147()?;
    verify_red09_boot_contract_and_crash_guard()?;
    verify_panel_framing_and_power_debounce()?;
    verify_touch_calibration_and_debouncer()?;
    verify_input_router()?;
    verify_platform_config_cbor()?;
    verify_rt_focus_word()?;
    verify_memory_budget()?;
    verify_dsp_neon_and_audio_engine_m1()?;
    verify_ui_render_pipeline()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_check_verifies_612_backlight_rt_sleep_codec_group_and_audio_engine_m1() {
        assert_eq!(verify_zero_flash_and_backlight_guards(), Ok(()));
        assert_eq!(verify_red09_boot_contract_and_crash_guard(), Ok(()));
        assert_eq!(verify_dsp_neon_and_audio_engine_m1(), Ok(()));
        assert_eq!(run_self_check(), Ok(()));
    }
}

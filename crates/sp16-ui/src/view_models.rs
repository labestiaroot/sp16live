#![forbid(unsafe_code)]

use sp16_core::RACK_COUNT;
use sp16_model::{AppModel, MASTER_FX_SLOT_COUNT};

#[derive(Clone, Debug, PartialEq)]
pub struct PluginScreenState {
    pub width: u16,
    pub height: u16,
    pub serial: u64,
    pub dirty_rects: Vec<(u16, u16, u16, u16)>,
    pub min_frame_ms: u32,
    pub last_frame_ms: u64,
}

impl PluginScreenState {
    pub fn new(width: u16, height: u16, min_frame_ms: u32) -> Self {
        Self {
            width,
            height,
            serial: 0,
            dirty_rects: Vec::new(),
            min_frame_ms,
            last_frame_ms: 0,
        }
    }

    pub fn mark_dirty(&mut self, x: u16, y: u16, w: u16, h: u16) {
        self.dirty_rects.push((x, y, w, h));
        self.serial = self.serial.wrapping_add(1);
    }

    pub fn take_dirty_rects(&mut self) -> Vec<(u16, u16, u16, u16)> {
        core::mem::take(&mut self.dirty_rects)
    }

    pub fn should_render(&self, now_ms: u64) -> bool {
        if self.last_frame_ms == 0 {
            true
        } else {
            now_ms.saturating_sub(self.last_frame_ms) >= u64::from(self.min_frame_ms)
        }
    }

    pub fn record_frame(&mut self, now_ms: u64) {
        self.last_frame_ms = now_ms;
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MixerView {
    pub bus_page: u8,
    pub send_return_zero: [bool; 2],
    pub send_chain_empty: [bool; 2],
    pub rack_muted: [bool; 16],
    pub track_vol_zero: [bool; 16],
    pub rack_vol_zero: [bool; 16],
    pub armed_mute_mask: u16,
    pub pre_fader_mask: [u16; 2],
}

impl MixerView {
    pub fn from_project(project: &AppModel, focus_rack: usize, bus_page: u8) -> Self {
        let fr = focus_rack.min(15);
        let mut rack_muted = [false; 16];
        let mut track_vol_zero = [false; 16];
        let mut rack_vol_zero = [false; 16];
        for (i, rack) in project.racks().iter().enumerate() {
            rack_muted[i] = rack.mute;
            rack_vol_zero[i] = rack.volume == 0.0;
        }
        for (t, track) in project.racks()[fr].tracks.iter().enumerate() {
            track_vol_zero[t] = track.volume == 0.0;
        }
        let send_return_zero = [project.send_a_vol() == 0, project.send_b_vol() == 0];
        let send_chain_empty = [
            project
                .global_buses()
                .send_a_fx
                .iter()
                .all(|s| s.descriptor.is_none()),
            project
                .global_buses()
                .send_b_fx
                .iter()
                .all(|s| s.descriptor.is_none()),
        ];
        let armed = project.arm_mute_latch().armed;
        let armed_mute_mask = if armed {
            project.arm_mute_latch().staged_track_toggle_masks[fr]
        } else {
            0
        };
        let mut pre_fader_mask = [0u16; 2];
        for (t, track) in project.racks()[fr].tracks.iter().enumerate() {
            if track.send_a_pre_fader {
                pre_fader_mask[0] |= 1u16 << t;
            }
            if track.send_b_pre_fader {
                pre_fader_mask[1] |= 1u16 << t;
            }
        }
        Self {
            bus_page,
            send_return_zero,
            send_chain_empty,
            rack_muted,
            track_vol_zero,
            rack_vol_zero,
            armed_mute_mask,
            pre_fader_mask,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub struct DeviceSlotSummary {
    pub occupied: bool,
    pub bypassed: bool,
    pub is_clap: bool,
    pub has_sidechain: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceMatrixView {
    pub track_slots: [[DeviceSlotSummary; 3]; 16],
    pub rack_slots: [[DeviceSlotSummary; 3]; 16],
    pub send_slots: [[DeviceSlotSummary; 3]; 2],
    pub master_slots: [DeviceSlotSummary; MASTER_FX_SLOT_COUNT],
    pub afs_assigned_rack: Option<u8>,
    pub revision: u64,
}

impl DeviceMatrixView {
    pub fn from_project(project: &AppModel, focus_rack: usize, revision: u64) -> Self {
        let fr = focus_rack.min(15);
        let empty = DeviceSlotSummary {
            occupied: false,
            bypassed: false,
            is_clap: false,
            has_sidechain: false,
        };
        let mut track_slots = [[empty; 3]; 16];
        for (t, track) in project.racks()[fr].tracks.iter().enumerate() {
            for (s, slot) in track.fx_slots.iter().enumerate() {
                track_slots[t][s] = DeviceSlotSummary {
                    occupied: slot.descriptor.is_some(),
                    bypassed: slot.bypassed,
                    is_clap: slot.descriptor.map(|d| d.is_plugin()).unwrap_or(false),
                    has_sidechain: slot.descriptor.is_some() && track.sidechain_source.is_some(),
                };
            }
        }
        let mut rack_slots = [[empty; 3]; 16];
        for (r, rack) in project.racks().iter().enumerate() {
            for (s, slot) in rack.fx_slots.iter().enumerate() {
                rack_slots[r][s] = DeviceSlotSummary {
                    occupied: slot.descriptor.is_some(),
                    bypassed: slot.bypassed,
                    is_clap: slot.descriptor.map(|d| d.is_plugin()).unwrap_or(false),
                    has_sidechain: false,
                };
            }
        }
        let mut send_slots = [[empty; 3]; 2];
        let send_fx: [&[sp16_model::FxSlotState]; 2] = [
            &project.global_buses().send_a_fx,
            &project.global_buses().send_b_fx,
        ];
        for (i, fx) in send_fx.iter().enumerate() {
            for (s, slot) in fx.iter().enumerate() {
                send_slots[i][s] = DeviceSlotSummary {
                    occupied: slot.descriptor.is_some(),
                    bypassed: slot.bypassed,
                    is_clap: slot.descriptor.map(|d| d.is_plugin()).unwrap_or(false),
                    has_sidechain: false,
                };
            }
        }
        let mut master_slots = [empty; MASTER_FX_SLOT_COUNT];
        for (s, slot) in project
            .global_buses()
            .master_fx
            .iter()
            .enumerate()
            .take(MASTER_FX_SLOT_COUNT)
        {
            master_slots[s] = DeviceSlotSummary {
                occupied: slot.descriptor.is_some(),
                bypassed: slot.bypassed,
                is_clap: slot.descriptor.map(|d| d.is_plugin()).unwrap_or(false),
                has_sidechain: false,
            };
        }
        let afs = project.afs();
        let afs_assigned_rack = if afs.enabled {
            Some(afs.target_rack)
        } else {
            None
        };
        Self {
            track_slots,
            rack_slots,
            send_slots,
            master_slots,
            afs_assigned_rack,
            revision,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneSlotView {
    pub index: u8,
    pub name: String,
    pub has_content: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneManagerView {
    pub scenes: Vec<SceneSlotView>,
    pub active_scene: u8,
    pub pending_scene: Option<u8>,
    pub pending_pattern: Option<u8>,
    pub revision: u64,
}

impl SceneManagerView {
    pub fn from_project(
        project: &AppModel,
        active_scene: u8,
        pending_scene: Option<u8>,
        pending_pattern: Option<u8>,
        revision: u64,
    ) -> Self {
        let mut scenes = Vec::with_capacity(RACK_COUNT);
        for (i, rack) in project.racks().iter().enumerate() {
            scenes.push(SceneSlotView {
                index: i as u8,
                name: rack.name.clone(),
                has_content: rack.tracks.iter().any(|t| t.sample_id.is_some()),
            });
        }
        Self {
            scenes,
            active_scene,
            pending_scene,
            pending_pattern,
            revision,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransportView {
    pub bpm: f32,
    pub playing: bool,
    pub recording: bool,
    pub active_rack: u8,
    pub active_track: u8,
    pub active_scene: u8,
    pub bar: u16,
    pub beat: u8,
    pub step: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedsView {
    pub meter_peaks_l: [f32; 16],
    pub meter_peaks_r: [f32; 16],
    pub master_l: f32,
    pub master_r: f32,
    pub dsp_load_pct: u8,
    pub cpu_pct: u8,
    pub temp_c: f32,
    pub playhead_step: u8,
    pub active_voices: u8,
}

impl FeedsView {
    pub fn sanitize(&mut self) {
        for v in self.meter_peaks_l.iter_mut() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        for v in self.meter_peaks_r.iter_mut() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        if !self.master_l.is_finite() {
            self.master_l = 0.0;
        }
        if !self.master_r.is_finite() {
            self.master_r = 0.0;
        }
        if !self.temp_c.is_finite() {
            self.temp_c = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_model::AppModel;

    #[test]
    fn plugin_screen_state_dirty_and_cadence() {
        let mut s = PluginScreenState::new(800, 480, 16);
        assert_eq!(s.width, 800);
        assert_eq!(s.height, 480);
        assert!(s.should_render(0));
        s.mark_dirty(1, 2, 3, 4);
        assert_eq!(s.serial, 1);
        let rects = s.take_dirty_rects();
        assert_eq!(rects, vec![(1, 2, 3, 4)]);
        assert!(s.dirty_rects.is_empty());
        s.record_frame(10);
        assert!(!s.should_render(20));
        assert!(s.should_render(30));
    }

    #[test]
    fn mixer_view_default_projection() {
        let model = AppModel::new();
        let mv = MixerView::from_project(&model, 0, 2);
        assert_eq!(mv.bus_page, 2);
        assert_eq!(mv.rack_muted, [false; 16]);
        assert_eq!(mv.track_vol_zero, [false; 16]);
        assert_eq!(mv.rack_vol_zero, [false; 16]);
        assert_eq!(mv.armed_mute_mask, 0);
    }

    #[test]
    fn device_matrix_view_default() {
        let model = AppModel::new();
        let dv = DeviceMatrixView::from_project(&model, 0, 7);
        assert_eq!(dv.revision, 7);
        assert!(dv.afs_assigned_rack.is_none());
        assert!(!dv.track_slots[0][0].occupied);
    }

    #[test]
    fn device_matrix_view_populates_all_four_master_fx_slots() {
        let mut model = AppModel::new();
        let descriptors = [
            sp16_model::FxDescriptorId::STOCK_FILTER,
            sp16_model::FxDescriptorId::STOCK_DELAY,
            sp16_model::FxDescriptorId::STOCK_REVERB,
            sp16_model::FxDescriptorId::STUDIO_EQ,
        ];
        for (slot, descriptor) in descriptors.iter().enumerate() {
            model.dispatch(sp16_model::Command::AssignFxSlot {
                target: sp16_model::FxSlotTarget::Master { slot: slot as u8 },
                descriptor: *descriptor,
            });
        }
        model.dispatch(sp16_model::Command::SetFxSlotBypass {
            target: sp16_model::FxSlotTarget::Master { slot: 3 },
            bypassed: true,
        });
        let dv = DeviceMatrixView::from_project(&model, 0, 11);
        assert_eq!(dv.master_slots.len(), MASTER_FX_SLOT_COUNT);
        for slot in &dv.master_slots {
            assert!(slot.occupied);
            assert!(!slot.is_clap);
            assert!(!slot.has_sidechain);
        }
        assert!(!dv.master_slots[0].bypassed);
        assert!(!dv.master_slots[2].bypassed);
        assert!(dv.master_slots[3].bypassed);
    }

    #[test]
    fn scene_manager_view_default() {
        let model = AppModel::new();
        let sv = SceneManagerView::from_project(&model, 1, Some(2), Some(3), 9);
        assert_eq!(sv.scenes.len(), 16);
        assert_eq!(sv.active_scene, 1);
        assert_eq!(sv.pending_scene, Some(2));
        assert_eq!(sv.pending_pattern, Some(3));
        assert_eq!(sv.revision, 9);
    }

    #[test]
    fn feeds_view_sanitize() {
        let mut f = FeedsView {
            meter_peaks_l: [f32::NAN; 16],
            meter_peaks_r: [f32::INFINITY; 16],
            master_l: f32::NAN,
            master_r: f32::NEG_INFINITY,
            dsp_load_pct: 0,
            cpu_pct: 0,
            temp_c: f32::NAN,
            playhead_step: 0,
            active_voices: 0,
        };
        f.sanitize();
        assert!(f.meter_peaks_l[0].is_finite());
        assert_eq!(f.meter_peaks_l[0], 0.0);
        assert_eq!(f.master_l, 0.0);
        assert_eq!(f.temp_c, 0.0);
    }
}

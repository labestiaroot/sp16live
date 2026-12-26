pub const RACK_COUNT: usize = 16;
pub const TRACK_COUNT: usize = 16;
pub const PATTERN_COUNT: usize = 16;
pub const FX_SLOT_COUNT: usize = 4;
pub const SEND_BUS_COUNT: usize = 4;
pub const STEP_COUNT: usize = 64;
pub const PPQ_PER_QUARTER: i64 = 960;

macro_rules! define_bounded_id {
    ($name:ident, $max:expr) => {
        #[repr(transparent)]
        #[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default)]
        pub struct $name(u8);

        impl $name {
            pub const MAX: u8 = $max;
            pub const COUNT: usize = ($max as usize) + 1;
            pub const ZERO: Self = Self(0);

            #[inline]
            pub const fn new(raw: u8) -> Option<Self> {
                if raw <= Self::MAX {
                    Some(Self(raw))
                } else {
                    None
                }
            }

            #[inline]
            pub const fn from_const(raw: u8) -> Self {
                assert!(raw <= Self::MAX, "bounded ID out of range");
                Self(raw)
            }

            #[inline]
            pub const fn clamped(raw: u8) -> Self {
                if raw <= Self::MAX {
                    Self(raw)
                } else {
                    Self(Self::MAX)
                }
            }

            #[inline]
            pub const fn get(self) -> u8 {
                self.0
            }

            #[inline]
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

define_bounded_id!(RackId, 15);
define_bounded_id!(TrackId, 15);
define_bounded_id!(PatternId, 15);
define_bounded_id!(FxSlotId, 3);
define_bounded_id!(SendBusId, 3);
define_bounded_id!(StepIdx, 63);

const _: () = {
    assert!(RackId::COUNT == RACK_COUNT);
    assert!(TrackId::COUNT == TRACK_COUNT);
    assert!(PatternId::COUNT == PATTERN_COUNT);
    assert!(FxSlotId::COUNT == FX_SLOT_COUNT);
    assert!(SendBusId::COUNT == SEND_BUS_COUNT);
    assert!(StepIdx::COUNT == STEP_COUNT);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_ids_enforce_exact_ranges() {
        assert_eq!(RackId::new(0).map(RackId::get), Some(0));
        assert_eq!(RackId::new(15).map(RackId::get), Some(15));
        assert_eq!(RackId::new(16), None);

        assert_eq!(TrackId::new(15).map(TrackId::index), Some(15));
        assert_eq!(TrackId::new(16), None);

        assert_eq!(PatternId::new(15).map(PatternId::get), Some(15));
        assert_eq!(PatternId::new(16), None);

        assert_eq!(FxSlotId::new(3).map(FxSlotId::get), Some(3));
        assert_eq!(FxSlotId::new(4), None);

        assert_eq!(SendBusId::new(3).map(SendBusId::get), Some(3));
        assert_eq!(SendBusId::new(4), None);

        assert_eq!(StepIdx::new(63).map(StepIdx::get), Some(63));
        assert_eq!(StepIdx::new(64), None);
        assert_eq!(StepIdx::clamped(200).get(), 63);
        assert_eq!(PPQ_PER_QUARTER, 960);
    }
}

//! WDDM 2.4 physical adapter performance data. The native SDK check verifies
//! these two layouts. Use only the main temperature sensor and main fan.

use std::mem::{offset_of, size_of};

#[repr(C)]
pub(super) struct Performance {
    index: u32,
    memory_counters: [u64; 5],
    fan_rpm: u32,
    power_tenths_percent: u32,
    temperature_deci_c: u32,
    powered: u8,
}

#[repr(C)]
pub(super) struct Caps {
    index: u32,
    bandwidth: [u64; 2],
    max_fan_rpm: u32,
    temperature_max: u32,
    temperature_warning: u32,
}

const _: () = {
    assert!(size_of::<Performance>() == 64);
    assert!(offset_of!(Performance, fan_rpm) == 48);
    assert!(offset_of!(Performance, temperature_deci_c) == 56);
    assert!(offset_of!(Performance, powered) == 60);
    assert!(size_of::<Caps>() == 40);
    assert!(offset_of!(Caps, max_fan_rpm) == 24);
    assert!(offset_of!(Caps, temperature_max) == 28);
};

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Thermals {
    pub temperature_deci_c: Option<u32>,
    pub fan_rpm: Option<u32>,
}

impl Caps {
    pub fn request(index: u32) -> Self {
        Self {
            index,
            bandwidth: [0; 2],
            max_fan_rpm: u32::MAX,
            temperature_max: u32::MAX,
            temperature_warning: u32::MAX,
        }
    }
}

impl Performance {
    pub fn request(index: u32) -> Self {
        Self {
            index,
            memory_counters: [0; 5],
            fan_rpm: u32::MAX,
            power_tenths_percent: 0,
            temperature_deci_c: u32::MAX,
            powered: u8::MAX,
        }
    }

    pub fn thermals(&self, index: u32, caps: &Caps) -> Thermals {
        if self.index != index || caps.index != index || self.powered != 1 {
            return Thermals::default();
        }
        // WDDM has no per-sensor validity bits. A zero can be missing data.
        // Use a broad sanity bound for deci-Celsius. The throttling and damage
        // thresholds are not ceilings on the sensor's current reading.
        let temperature_deci_c = ((1..=2000).contains(&caps.temperature_max)
            && (1..=2000).contains(&self.temperature_deci_c))
        .then_some(self.temperature_deci_c);
        let fan_rpm = (caps.max_fan_rpm < u32::MAX
            && (1..=caps.max_fan_rpm).contains(&self.fan_rpm))
        .then_some(self.fan_rpm);
        Thermals {
            temperature_deci_c,
            fan_rpm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Performance, Caps) {
        let mut data = Performance::request(2);
        data.powered = 1;
        data.temperature_deci_c = 657;
        data.fan_rpm = 1300;
        let mut caps = Caps::request(2);
        caps.temperature_max = 1100;
        caps.temperature_warning = 900;
        caps.max_fan_rpm = 2500;
        (data, caps)
    }

    #[test]
    fn both_queries_must_refer_to_the_same_powered_node() {
        let (mut data, mut caps) = fixture();
        let missing = Thermals::default();
        assert_eq!(Performance::request(2).thermals(2, &caps), missing);
        assert_eq!(data.thermals(2, &Caps::request(2)), missing);
        assert_eq!(data.thermals(0, &caps), missing);
        caps.index = 0;
        assert_eq!(data.thermals(2, &caps), missing);
        assert_eq!(data.thermals(0, &caps), missing);
        caps.index = 2;
        for powered in [0, 2, u8::MAX] {
            data.powered = powered;
            assert_eq!(data.thermals(2, &caps), missing);
        }
    }

    #[test]
    fn temperature_never_substitutes_a_threshold_or_masks_a_good_fan() {
        let (mut data, mut caps) = fixture();
        for reading in [1, 657, 900, 1015, 1101, 2000] {
            data.temperature_deci_c = reading;
            assert_eq!(data.thermals(2, &caps).temperature_deci_c, Some(reading));
        }
        for invalid in [0, 2001, u32::MAX] {
            data.temperature_deci_c = invalid;
            let actual = data.thermals(2, &caps);
            assert_eq!(actual.temperature_deci_c, None);
            assert_eq!(actual.fan_rpm, Some(1300));
            data.temperature_deci_c = 657;
            caps.temperature_max = invalid;
            assert_eq!(data.thermals(2, &caps), actual);
            caps.temperature_max = 1100;
        }
    }

    #[test]
    fn ambiguous_stopped_or_out_of_range_fans_do_not_hide_temperature() {
        let (mut data, mut caps) = fixture();
        for (rpm, limit, expected) in [
            (0, 2500, None),
            (1, 0, None),
            (1300, u32::MAX, None),
            (2501, 2500, None),
            (u32::MAX, u32::MAX, None),
            (2500, 2500, Some(2500)),
        ] {
            data.fan_rpm = rpm;
            caps.max_fan_rpm = limit;
            let actual = data.thermals(2, &caps);
            assert_eq!(actual.fan_rpm, expected);
            assert_eq!(actual.temperature_deci_c, Some(657));
        }
    }
}

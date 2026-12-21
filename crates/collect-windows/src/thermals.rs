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
    power_state_override: u8,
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
    assert!(offset_of!(Performance, power_state_override) == 60);
    assert!(size_of::<Caps>() == 40);
    assert!(offset_of!(Caps, max_fan_rpm) == 24);
    assert!(offset_of!(Caps, temperature_max) == 28);
};

/// What one physical GPU says about one sensor.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) enum Sensor {
    /// The query failed or returned an impossible value.
    #[default]
    Unknown,
    /// The GPU answered and reports no such sensor.
    Absent,
    Reading(u32),
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Thermals {
    pub temperature_deci_c: Sensor,
    pub fan_rpm: Sensor,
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
            power_state_override: u8::MAX,
        }
    }

    pub fn thermals(&self, index: u32, caps: &Caps) -> Thermals {
        if self.index != index || caps.index != index {
            return Thermals::default();
        }
        // Neither the power state flag nor the damage threshold says whether a
        // sensor works. A discrete card can keep the flag at 0 under full load,
        // and an integrated GPU can report a temperature without a threshold.
        // Use a broad sanity bound for deci-Celsius instead.
        let temperature_deci_c = match self.temperature_deci_c {
            0 => Sensor::Absent,
            value @ 1..=2000 => Sensor::Reading(value),
            _ => Sensor::Unknown,
        };
        // Without a rated maximum there is no fan. With one, zero is a stopped
        // fan. The measured speed can pass the rated maximum.
        const MAX_RPM: u32 = u16::MAX as u32;
        let fan_rpm = match (caps.max_fan_rpm, self.fan_rpm) {
            (0, _) => Sensor::Absent,
            (1..=MAX_RPM, value @ 0..=MAX_RPM) => Sensor::Reading(value),
            _ => Sensor::Unknown,
        };
        Thermals {
            temperature_deci_c,
            fan_rpm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sensor::{Absent, Reading, Unknown};
    use super::*;

    fn fixture() -> (Performance, Caps) {
        let mut data = Performance::request(2);
        data.power_state_override = 1;
        data.temperature_deci_c = 657;
        data.fan_rpm = 1300;
        let mut caps = Caps::request(2);
        caps.temperature_max = 1100;
        caps.temperature_warning = 900;
        caps.max_fan_rpm = 2500;
        (data, caps)
    }

    #[test]
    fn both_queries_must_refer_to_the_same_node() {
        let (data, mut caps) = fixture();
        let unknown = Thermals::default();
        assert_eq!(Performance::request(2).thermals(2, &caps), unknown);
        assert_eq!(data.thermals(0, &caps), unknown);
        caps.index = 0;
        assert_eq!(data.thermals(2, &caps), unknown);
        assert_eq!(data.thermals(0, &caps), unknown);
    }

    #[test]
    fn the_power_state_flag_does_not_decide_whether_a_sensor_counts() {
        let (mut data, caps) = fixture();
        for flag in [0, 1, 2, u8::MAX] {
            data.power_state_override = flag;
            let actual = data.thermals(2, &caps);
            assert_eq!(actual.temperature_deci_c, Reading(657), "flag {flag}");
            assert_eq!(actual.fan_rpm, Reading(1300), "flag {flag}");
        }
    }

    #[test]
    fn a_missing_damage_threshold_does_not_hide_the_temperature() {
        let (mut data, mut caps) = fixture();
        for threshold in [0, 900, 2001, u32::MAX] {
            caps.temperature_max = threshold;
            for reading in [1, 657, 900, 1015, 1101, 2000] {
                data.temperature_deci_c = reading;
                let actual = data.thermals(2, &caps).temperature_deci_c;
                assert_eq!(actual, Reading(reading));
            }
        }
    }

    #[test]
    fn zero_temperature_means_no_sensor_and_an_impossible_one_is_unknown() {
        let (mut data, caps) = fixture();
        for (reading, expected) in [(0, Absent), (2001, Unknown), (u32::MAX, Unknown)] {
            data.temperature_deci_c = reading;
            let actual = data.thermals(2, &caps);
            assert_eq!(actual.temperature_deci_c, expected);
            assert_eq!(actual.fan_rpm, Reading(1300));
        }
    }

    #[test]
    fn stopped_and_missing_fans_are_told_apart_without_hiding_temperature() {
        let (mut data, mut caps) = fixture();
        for (rpm, limit, expected) in [
            (0, 2500, Reading(0)),
            (2500, 2500, Reading(2500)),
            // A rated maximum is not a ceiling on the measured speed.
            (2501, 2500, Reading(2501)),
            (65_535, 2500, Reading(65_535)),
            (0, 0, Absent),
            (65_536, 2500, Unknown),
            (u32::MAX, 2500, Unknown),
            (1300, 65_536, Unknown),
            (1300, u32::MAX, Unknown),
        ] {
            data.fan_rpm = rpm;
            caps.max_fan_rpm = limit;
            let actual = data.thermals(2, &caps);
            assert_eq!(actual.fan_rpm, expected, "{rpm} of {limit}");
            assert_eq!(actual.temperature_deci_c, Reading(657));
        }
    }
}

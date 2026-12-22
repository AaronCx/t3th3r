//! WDDM 2.4 physical adapter performance data. The native SDK check verifies
//! these two layouts. Use only the main temperature sensor and main fan.

use std::mem::{offset_of, size_of};
use t3th3r_proto::v2::Reason;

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

/// What one physical GPU says about one sensor. `not_present` means that the
/// GPU answered and reports no such sensor.
pub(super) type Sensor = Result<u32, Reason>;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Thermals {
    pub temperature_deci_c: Sensor,
    pub fan_rpm: Sensor,
}

impl Default for Thermals {
    fn default() -> Self {
        Self::missing(Reason::READ_FAILED)
    }
}

// NTSTATUS values from ntstatus.h.
const NOT_SUPPORTED: i32 = 0xC000_00BB_u32 as i32;
const ACCESS_DENIED: i32 = 0xC000_0022_u32 as i32;

impl Thermals {
    fn missing(reason: Reason) -> Self {
        Self {
            temperature_deci_c: Err(reason.clone()),
            fan_rpm: Err(reason),
        }
    }

    pub fn from_queries(
        index: u32,
        caps: Result<Caps, i32>,
        data: Result<Performance, i32>,
    ) -> Self {
        match (caps, data) {
            (Ok(caps), Ok(data)) => data.thermals(index, &caps),
            (Err(NOT_SUPPORTED), Err(NOT_SUPPORTED)) => Self::missing(Reason::NOT_PRESENT),
            (Err(ACCESS_DENIED), _) | (_, Err(ACCESS_DENIED)) => {
                Self::missing(Reason::ACCESS_DENIED)
            }
            _ => Self::default(),
        }
    }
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
        // Neither the power state flag nor a missing limit says that a sensor
        // is broken. A discrete card can keep the flag at 0 under full load,
        // and an integrated GPU can report a temperature without a threshold.
        // A sensor is absent only if its reading and its limit are both zero.
        let temperature_deci_c = match (caps.temperature_max, self.temperature_deci_c) {
            (0, 0) => Err(Reason::NOT_PRESENT),
            // A broad sanity bound for deci-Celsius.
            (_, value @ 1..=2000) => Ok(value),
            _ => Err(Reason::OUT_OF_RANGE),
        };
        // With a rated maximum, zero is a stopped fan. The measured speed can
        // pass the rated maximum. u16::MAX is a common marker for no value.
        const MAX_RPM: u32 = u16::MAX as u32 - 1;
        let fan_rpm = match (caps.max_fan_rpm, self.fan_rpm) {
            (0, 0) => Err(Reason::NOT_PRESENT),
            (0, value @ 1..=MAX_RPM) => Ok(value),
            (rated @ 1..=MAX_RPM, value @ 0..=MAX_RPM) if value <= rated * 2 => Ok(value),
            _ => Err(Reason::OUT_OF_RANGE),
        };
        Thermals {
            temperature_deci_c,
            fan_rpm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABSENT: Sensor = Err(Reason::NOT_PRESENT);
    const IMPOSSIBLE: Sensor = Err(Reason::OUT_OF_RANGE);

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
        let unanswered = Performance::request(2).thermals(2, &caps);
        assert_eq!(unanswered, Thermals::missing(Reason::OUT_OF_RANGE));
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
            assert_eq!(actual.temperature_deci_c, Ok(657), "flag {flag}");
            assert_eq!(actual.fan_rpm, Ok(1300), "flag {flag}");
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
                assert_eq!(actual, Ok(reading));
            }
        }
    }

    #[test]
    fn a_sensor_is_absent_only_if_reading_and_limit_agree() {
        let (mut data, mut caps) = fixture();
        for (reading, threshold, expected) in [
            (0, 0, ABSENT),
            // A card that has a threshold also has a sensor.
            (0, 1100, IMPOSSIBLE),
            (0, u32::MAX, IMPOSSIBLE),
            (2001, 1100, IMPOSSIBLE),
            (u32::MAX, 0, IMPOSSIBLE),
        ] {
            data.temperature_deci_c = reading;
            caps.temperature_max = threshold;
            let actual = data.thermals(2, &caps);
            assert_eq!(
                actual.temperature_deci_c, expected,
                "{reading}, {threshold}"
            );
            assert_eq!(actual.fan_rpm, Ok(1300));
        }
    }

    #[test]
    fn stopped_and_missing_fans_are_told_apart_without_hiding_temperature() {
        let (mut data, mut caps) = fixture();
        for (rpm, limit, expected) in [
            (0, 0, ABSENT),
            // A turning fan exists, even if the driver states no maximum.
            (1300, 0, Ok(1300)),
            (0, 2500, Ok(0)),
            (2500, 2500, Ok(2500)),
            // A rated maximum is not a ceiling on the measured speed.
            (2501, 2500, Ok(2501)),
            (5000, 2500, Ok(5000)),
            (5001, 2500, IMPOSSIBLE),
            // Drivers use the largest 16-bit number for a missing value.
            (65_535, 0, IMPOSSIBLE),
            (65_535, 60_000, IMPOSSIBLE),
            (u32::MAX, 2500, IMPOSSIBLE),
            (1300, 65_535, IMPOSSIBLE),
            (1300, u32::MAX, IMPOSSIBLE),
        ] {
            data.fan_rpm = rpm;
            caps.max_fan_rpm = limit;
            let actual = data.thermals(2, &caps);
            assert_eq!(actual.fan_rpm, expected, "{rpm} of {limit}");
            assert_eq!(actual.temperature_deci_c, Ok(657));
        }
    }

    #[test]
    fn a_driver_without_sensor_support_has_no_sensors_and_a_failed_query_is_unknown() {
        let absent = Thermals::missing(Reason::NOT_PRESENT);
        let denied = Thermals::missing(Reason::ACCESS_DENIED);
        let caps = |status: Option<i32>| status.map_or(Ok(fixture().1), Err);
        let data = |status: Option<i32>| status.map_or(Ok(fixture().0), Err);
        let good = Thermals::from_queries(2, caps(None), data(None));
        assert_eq!(good.temperature_deci_c, Ok(657));
        for (first, second, expected) in [
            (Some(NOT_SUPPORTED), Some(NOT_SUPPORTED), absent),
            (Some(NOT_SUPPORTED), None, Thermals::default()),
            (None, Some(NOT_SUPPORTED), Thermals::default()),
            (Some(1), Some(1), Thermals::default()),
            (Some(ACCESS_DENIED), Some(ACCESS_DENIED), denied.clone()),
            (Some(NOT_SUPPORTED), Some(ACCESS_DENIED), denied),
        ] {
            let actual = Thermals::from_queries(2, caps(first), data(second));
            assert_eq!(actual, expected, "{first:?} {second:?}");
        }
    }
}

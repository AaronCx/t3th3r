use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const KIND: &str = "nvidia_telemetry";
const SCOPE: &str = "single_nvml_device";
const SOURCE: &str = "windows_nvml";
const MAX_UNIX_MS: u64 = 9_007_199_254_740_991;
const MAX_CELSIUS: u32 = 200;
const MAX_WATTS: u32 = 10_000;
const MILLIWATTS_PER_WATT: u32 = 1_000;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    LibraryUnavailable,
    TrustRejected,
    SignatureUnverified,
    DriverLoadRejected,
    DriverError,
    DeviceScope,
    SensorUnavailable,
    InvalidReading,
    Timing,
    Timeout,
    WorkerError,
}

impl Reason {
    const LOCAL: [Self; 3] = [Self::SensorUnavailable, Self::InvalidReading, Self::Timing];
    const SHARED: [Self; 8] = [
        Self::LibraryUnavailable,
        Self::TrustRejected,
        Self::SignatureUnverified,
        Self::DriverLoadRejected,
        Self::DriverError,
        Self::DeviceScope,
        Self::Timeout,
        Self::WorkerError,
    ];
}

/// Internal worker transport. The raw units are Celsius and milliwatts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reading {
    Measured { raw: u32, observed_at_unix_ms: u64 },
    Unavailable(Reason),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Readings {
    pub temperature: Reading,
    pub power: Reading,
}

impl Readings {
    pub fn failed(reason: Reason) -> Self {
        Self {
            temperature: Reading::Unavailable(reason),
            power: Reading::Unavailable(reason),
        }
    }

    pub fn consistent_scope(self) -> bool {
        [self.temperature, self.power]
            .into_iter()
            .all(|reading| match reading {
                Reading::Unavailable(reason) => {
                    Reason::LOCAL.contains(&reason) || self == Self::failed(reason)
                }
                Reading::Measured { .. } => true,
            })
    }
}

/// Builds the standalone Windows NVIDIA report from worker readings.
///
/// `attempted_at_unix_ms` must be a positive, JavaScript-safe integer.
pub fn report(attempted_at_unix_ms: u64, readings: Readings) -> Value {
    assert!((1..=MAX_UNIX_MS).contains(&attempted_at_unix_ms));
    let readings = if readings.consistent_scope() {
        readings
    } else {
        Readings::failed(Reason::WorkerError)
    };

    json!({
        "kind": KIND,
        "version": 1,
        "agent_version": env!("CARGO_PKG_VERSION"),
        "platform": "windows",
        "scope": SCOPE,
        "metrics": {
            "temperature": reading_json(readings.temperature, attempted_at_unix_ms, "celsius", MAX_CELSIUS,
                |raw| json!(raw)),
            "power": reading_json(readings.power, attempted_at_unix_ms, "watts", MAX_WATTS * MILLIWATTS_PER_WATT,
                |raw| json!(f64::from(raw) / f64::from(MILLIWATTS_PER_WATT))),
        }
    })
}

fn reading_json(
    reading: Reading,
    attempted_at_unix_ms: u64,
    unit: &str,
    maximum_raw: u32,
    value: impl FnOnce(u32) -> Value,
) -> Value {
    let reason = match reading {
        Reading::Unavailable(reason) => reason,
        Reading::Measured {
            raw,
            observed_at_unix_ms,
        } => {
            if !(attempted_at_unix_ms..=MAX_UNIX_MS).contains(&observed_at_unix_ms) {
                Reason::Timing
            } else if !(1..=maximum_raw).contains(&raw) {
                Reason::InvalidReading
            } else {
                return json!({
                    "status": "measured",
                    "value": value(raw),
                    "unit": unit,
                    "source": SOURCE,
                    "observed_at_unix_ms": observed_at_unix_ms,
                });
            }
        }
    };

    json!({
        "status": "unavailable",
        "unit": unit,
        "source": SOURCE,
        "attempted_at_unix_ms": attempted_at_unix_ms,
        "reason": reason,
    })
}

// Source-wide failures invalidate both fields. Only sensor-specific failures
// and individual retrieval timing errors may coexist with a measured value.
fn scope_rules() -> Vec<Value> {
    let pair = |rule: Value| {
        json!({
            "type": "object", "properties": {"temperature": rule, "power": rule}
        })
    };
    let mut rules = vec![pair(json!({
        "type": "object", "properties": {"reason": {"enum": Reason::LOCAL}}
    }))];
    for reason in Reason::SHARED {
        rules.push(pair(json!({
            "type": "object", "required": ["reason"], "properties": {"reason": {"const": reason}}
        })));
    }
    rules
}

pub fn schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "T3TH3R Windows NVIDIA telemetry v1",
        "type": "object",
        "additionalProperties": false,
        "required": ["kind", "version", "agent_version", "platform", "scope", "metrics"],
        "properties": {
            "kind": {"const": KIND},
            "version": {"const": 1},
            "agent_version": {"const": env!("CARGO_PKG_VERSION")},
            "platform": {"const": "windows"},
            "scope": {
                "const": SCOPE,
                "description": "Targets the sole device enumerated by NVML v2. No DXGI mapping, all-GPU or system aggregate is implied. An unavailable report does not establish that this device exists."
            },
            "metrics": {
                "type": "object",
                "additionalProperties": false,
                "required": ["temperature", "power"],
                "oneOf": scope_rules(),
                "properties": {
                    "temperature": reading_schema("celsius", "NVML GPU temperature in whole degrees Celsius.",
                        json!({"type": "integer", "minimum": 1, "maximum": MAX_CELSIUS})),
                    "power": reading_schema("watts",
                        "Power drawn by the GPU and associated circuitry, converted from milliwatts. NVML reports a one-second average on Ampere (except GA100) and newer GPUs, and instantaneous power on GA100 and older GPUs.",
                        json!({"type": "number", "minimum": 0.001, "maximum": MAX_WATTS, "multipleOf": 0.001})),
                }
            }
        }
    })
}

fn reading_schema(unit: &str, description: &str, value: Value) -> Value {
    let reasons = [Reason::LOCAL.as_slice(), Reason::SHARED.as_slice()].concat();
    json!({
        "description": description,
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["status", "value", "unit", "source", "observed_at_unix_ms"],
                "properties": {
                    "status": {"const": "measured"},
                    "value": value,
                    "unit": {"const": unit},
                    "source": {"const": SOURCE},
                    "observed_at_unix_ms": {
                        "type": "integer", "minimum": 1, "maximum": MAX_UNIX_MS,
                        "description": "Retrieval time in Unix milliseconds. The sensor sample age is unknown."
                    }
                }
            },
            {
                "type": "object",
                "additionalProperties": false,
                "required": ["status", "unit", "source", "attempted_at_unix_ms", "reason"],
                "properties": {
                    "status": {"const": "unavailable"},
                    "unit": {"const": unit},
                    "source": {"const": SOURCE},
                    "attempted_at_unix_ms": {
                        "type": "integer", "minimum": 1, "maximum": MAX_UNIX_MS,
                        "description": "Start of the collection attempt in Unix milliseconds."
                    },
                    "reason": {"enum": reasons}
                }
            }
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(raw: u32, observed_at_unix_ms: u64) -> Reading {
        Reading::Measured {
            raw,
            observed_at_unix_ms,
        }
    }

    #[test]
    fn report_has_a_separate_shape_and_converts_power() {
        let readings = Readings {
            temperature: measured(61, 1001),
            power: measured(12_345, 1002),
        };

        assert_eq!(
            report(1000, readings),
            json!({
                "kind": "nvidia_telemetry",
                "version": 1,
                "agent_version": env!("CARGO_PKG_VERSION"),
                "platform": "windows",
                "scope": "single_nvml_device",
                "metrics": {
                    "temperature": {"status": "measured", "value": 61, "unit": "celsius",
                        "source": "windows_nvml", "observed_at_unix_ms": 1001},
                    "power": {"status": "measured", "value": 12.345, "unit": "watts",
                        "source": "windows_nvml", "observed_at_unix_ms": 1002},
                }
            })
        );
    }

    #[test]
    fn report_preserves_valid_bounds_and_suppresses_invalid_readings_independently() {
        for (temperature, power, observed) in [(1, 1, 1000), (200, 10_000_000, MAX_UNIX_MS)] {
            let metrics = &report(
                1000,
                Readings {
                    temperature: measured(temperature, observed),
                    power: measured(power, observed),
                },
            )["metrics"];
            assert_eq!(metrics["temperature"]["value"], temperature);
            assert_eq!(metrics["power"]["value"], f64::from(power) / 1000.0);
        }
        for (temperature, power, reason) in [
            (
                measured(0, 1001),
                measured(10_000_001, 1001),
                "invalid_reading",
            ),
            (measured(201, 1001), measured(0, 1001), "invalid_reading"),
            (measured(75, 0), measured(12_000, MAX_UNIX_MS + 1), "timing"),
        ] {
            let metrics = &report(1000, Readings { temperature, power })["metrics"];
            for (name, unit) in [("temperature", "celsius"), ("power", "watts")] {
                assert_eq!(
                    metrics[name],
                    json!({
                        "status": "unavailable", "unit": unit, "source": "windows_nvml",
                        "attempted_at_unix_ms": 1000, "reason": reason,
                    })
                );
            }
        }
        let mixed = report(
            1000,
            Readings {
                temperature: measured(61, 999),
                power: measured(12_345, 1000),
            },
        );
        assert_eq!(mixed["metrics"]["temperature"]["reason"], "timing");
        assert_eq!(mixed["metrics"]["power"]["status"], "measured");
    }

    #[test]
    fn worker_transport_round_trips_and_rejects_extra_fields() {
        let readings = Readings {
            temperature: measured(61, 1001),
            power: Reading::Unavailable(Reason::SensorUnavailable),
        };
        let wire = serde_json::to_value(readings).unwrap();
        assert_eq!(
            serde_json::from_value::<Readings>(wire.clone()).unwrap(),
            readings
        );

        let mut extra_field = wire.clone();
        extra_field["extra"] = json!(true);
        assert!(serde_json::from_value::<Readings>(extra_field).is_err());

        let mut extra_field = wire.clone();
        extra_field["temperature"]["measured"]["extra"] = json!(true);
        assert!(serde_json::from_value::<Readings>(extra_field).is_err());

        let mut unknown_reason = wire;
        unknown_reason["power"]["unavailable"] = json!("unknown_reason");
        assert!(serde_json::from_value::<Readings>(unknown_reason).is_err());

        let failed = report(1000, Readings::failed(Reason::WorkerError));
        for metric in ["temperature", "power"] {
            assert_eq!(failed["metrics"][metric]["reason"], "worker_error");
        }
    }

    #[test]
    fn shared_failures_always_suppress_both_values() {
        for reason in Reason::SHARED {
            let mixed = Readings {
                temperature: Reading::Unavailable(reason),
                power: measured(80_000, 1002),
            };
            assert!(!mixed.consistent_scope());
            assert_eq!(
                report(1000, mixed),
                report(1000, Readings::failed(Reason::WorkerError))
            );
            assert!(Readings::failed(reason).consistent_scope());
        }
    }
}

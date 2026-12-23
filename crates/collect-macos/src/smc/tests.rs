use super::*;
use std::mem::align_of;

// Check every request byte against an independent script of the permitted
// conversation, including padding. No real IOKit connection is needed.
fn simulate(
    fans: &[(f32, f32)],
    reply: impl FnMut(usize, &mut [u8; 80]) -> Option<usize>,
) -> Option<u64> {
    simulated(fans, reply).ok().flatten()
}

fn simulated(
    fans: &[(f32, f32)],
    mut reply: impl FnMut(usize, &mut [u8; 80]) -> Option<usize>,
) -> Result<Option<u64>, Reason> {
    let mut calls = 0;
    let peak = maximum_rpm(&mut |request, output| {
        let call = calls;
        calls += 1;
        let step = call / 2;
        let mut expected = [0; 80];
        output.0.fill(0);
        let mut metadata = [0; 9];
        let mut payload = [0; 4];
        if step == 0 || step == 1 + 2 * fans.len() {
            expected[..4].copy_from_slice(b"muNF");
            metadata[..8].copy_from_slice(b"\x01\0\0\0 8iu");
            payload[0] = fans.len() as u8;
        } else {
            let index = (step - 1) / 2;
            let (actual, limit) = fans[index];
            let digit = b'0' + index as u8;
            if step % 2 == 1 {
                expected[..4].copy_from_slice(&[b'x', b'M', digit, b'F']);
                payload = limit.to_le_bytes();
            } else {
                expected[..4].copy_from_slice(&[b'c', b'A', digit, b'F']);
                payload = actual.to_le_bytes();
            }
            metadata[..8].copy_from_slice(b"\x04\0\0\0 tlf");
        }
        metadata[8] = 0x80;
        if call % 2 == 1 {
            expected[42] = 5;
            expected[28..37].copy_from_slice(&metadata);
            output.0[48..52].copy_from_slice(&payload);
        } else {
            expected[42] = 9;
            output.0[28..37].copy_from_slice(&metadata);
        }
        assert_eq!(request.0, expected);
        reply(call, &mut output.0)
    });
    if let Ok(Some(_)) = peak {
        assert_eq!(calls, 4 + 4 * fans.len());
    }
    peak
}

fn reading(fans: &[(f32, f32)]) -> Option<u64> {
    simulate(fans, |_, _| Some(80))
}

#[test]
fn fixed_reads_require_a_complete_pass_and_round_the_maximum_once() {
    assert_eq!(size_of::<Message>(), 80);
    assert_eq!(align_of::<Message>(), 4);
    assert_eq!(reading(&[(0.0, 5000.0)]), Some(0));
    assert_eq!(reading(&[(1250.5, 4200.0), (1200.0, 5000.0)]), Some(1251));
    assert_eq!(reading(&[(130.0, 250.0), (741.49, 800.0)]), Some(741));
    assert_eq!(reading(&[(65535.0, 65535.0); 10]), Some(65535));
}

#[test]
fn keeps_a_fan_that_runs_slightly_above_its_rated_maximum() {
    assert_eq!(reading(&[(4903.0, 4900.0)]), Some(4903));
    assert_eq!(reading(&[(1200.0, 4900.0), (5300.0, 4900.0)]), Some(5300));
    // Headroom never extends past the range of the exported field.
    assert_eq!(reading(&[(65535.0, 60000.0)]), Some(65535));
    assert_eq!(reading(&[(65536.0, 65535.0)]), None);
}

#[test]
fn rejects_empty_oversized_and_changing_sets_without_extra_keys() {
    for count in [0, 11, 255] {
        let mut calls = 0;
        assert_eq!(
            simulate(&vec![(1.0, 2.0); count], |_, _| {
                calls += 1;
                Some(80)
            }),
            None
        );
        assert_eq!(calls, 2);
    }
    for field in [Field::Actual(10), Field::Maximum(255)] {
        let read = field.read(&mut |_, _| panic!("unexpected request"));
        assert_eq!(read, Err(Missing::Failed));
    }
    assert_eq!(
        simulate(&[(1000.0, 2000.0)], |call, bytes| {
            if call == 7 {
                bytes[48] = 2;
            }
            Some(80)
        }),
        None
    );
}

#[test]
fn a_count_of_zero_means_that_there_is_no_fan() {
    let all = |_, _: &mut [u8; 80]| Some(80);
    assert_eq!(simulated(&[], all), Ok(None));
    let fans = [(2100.0, 5000.0), (0.0, 5000.0)];
    assert_eq!(simulated(&fans, all), Ok(Some(2100)));
    assert_eq!(simulated(&[(1.0, 2.0); 11], all), Err(Reason::OUT_OF_RANGE));
    assert_eq!(
        simulated(&[(5600.0, 5000.0)], all),
        Err(Reason::OUT_OF_RANGE)
    );
    // Two calls per read: the count, a maximum and a speed per fan, the count again.
    for bad in 0..12 {
        let reason = if bad < 2 {
            Reason::READ_FAILED
        } else {
            Reason::INCOMPLETE
        };
        let read = simulated(&fans, |call, _| (call != bad).then_some(80));
        assert_eq!(read, Err(reason), "{bad}");
    }
}

#[test]
fn a_controller_without_a_key_for_the_count_means_that_there_is_no_fan() {
    let fans = [(2100.0, 5000.0), (0.0, 5000.0)];
    // One reply says that the key does not exist, with one byte changed.
    let read = |bad, offset: usize, value, size| {
        simulated(&fans, |call, bytes| {
            if call != bad {
                return Some(80);
            }
            bytes[40] = 132;
            bytes[offset] = value;
            size
        })
    };
    assert_eq!(read(0, 40, 132, Some(80)), Ok(None));
    // The other bytes of this reply do not matter.
    for offset in [4, 28, 32, 36, 39, 43, 48, 79] {
        assert_eq!(read(0, offset, 0xff, Some(80)), Ok(None), "{offset}");
    }
    // Any doubt about the reply is a failed read, not a Mac without a fan.
    for result in [1, 131, 133, 255] {
        let failed = read(0, 40, result, Some(80));
        assert_eq!(failed, Err(Reason::READ_FAILED), "{result}");
    }
    for offset in [0, 1, 2, 3, 41, 42] {
        let failed = read(0, offset, 1, Some(80));
        assert_eq!(failed, Err(Reason::READ_FAILED), "{offset}");
    }
    for size in [None, Some(0), Some(79), Some(81)] {
        let failed = read(0, 40, 132, size);
        assert_eq!(failed, Err(Reason::READ_FAILED), "{size:?}");
    }
    // The key was described, so it exists.
    assert_eq!(read(1, 40, 132, Some(80)), Err(Reason::READ_FAILED));
    // The number of fans is known, so there is a fan.
    for later in 2..12 {
        let failed = read(later, 40, 132, Some(80));
        assert_eq!(failed, Err(Reason::INCOMPLETE), "{later}");
    }
}

#[test]
fn every_transport_and_status_error_discards_the_whole_set() {
    let request = Message([0; 80]);
    assert!(request.send(&mut |_, _| Some(80)).is_err());
    let fans = [(2100.0, 5000.0), (0.0, 5000.0)];
    for bad in 0..12 {
        for size in [None, Some(0), Some(79), Some(81)] {
            assert_eq!(
                simulate(&fans, |i, _| if i == bad { size } else { Some(80) }),
                None
            );
        }
        // Check both metadata and data replies, including unexpected echoes.
        for offset in [0, 28, 32, 36, 40, 41, 42] {
            if offset == 36 && bad % 2 == 0 {
                // The metadata operation itself returns attributes.
                continue;
            }
            // An error, and never a Mac without a fan.
            let read = simulated(&fans, |i, bytes| {
                if i == bad {
                    bytes[offset] ^= 0xff;
                }
                Some(80)
            });
            assert!(read.is_err(), "{bad} {offset}");
        }
    }
}

#[test]
fn rejects_invalid_fan_values_even_below_another_valid_peak() {
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -1.0,
        0.01,
        1101.0,
    ] {
        assert_eq!(reading(&[(4200.0, 4500.0), (bad, 1000.0)]), None);
    }
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -1.0,
        0.0,
        0.99,
        65536.0,
    ] {
        assert_eq!(reading(&[(4200.0, 4500.0), (0.0, bad)]), None);
    }
}

// Serve float keys in one fixed order and check every request byte. A reading
// of None stands for a key that this Mac does not have.
fn serve<T>(
    keys: &[([u8; 4], Option<f32>)],
    read: impl FnOnce(&mut Exchange<'_>) -> Result<T, Reason>,
) -> (Result<T, Reason>, usize) {
    let mut calls = 0;
    let result = read(&mut |request, output| {
        let (key, value) = keys[calls / 2];
        let mut expected = [0; 80];
        expected[..4].copy_from_slice(&u32::from_be_bytes(key).to_le_bytes());
        output.0.fill(0);
        if calls % 2 == 0 {
            expected[42] = 9;
            output.0[28..37].copy_from_slice(b"\x04\0\0\0 tlf\x80");
            if value.is_none() {
                output.0[40] = 0x84;
            }
        } else {
            expected[42] = 5;
            expected[28..37].copy_from_slice(b"\x04\0\0\0 tlf\x80");
            output.0[48..52].copy_from_slice(&value.unwrap().to_le_bytes());
        }
        assert_eq!(request.0, expected);
        calls += 1;
        Some(80)
    });
    (result, calls)
}

const CHIPS: [Chip; 4] = [Chip::M1, Chip::M2, Chip::M3, Chip::M4];

fn hottest(chip: Chip, change: impl Fn(usize) -> Option<f32>) -> Result<f64, Reason> {
    let sensors = chip.die_sensors().iter().enumerate();
    let keys: Vec<_> = sensors.map(|(n, &&key)| (key, change(n))).collect();
    let (peak, calls) = serve(&keys, |exchange| hottest_die(chip, exchange));
    if peak.is_ok() {
        assert_eq!(calls, 2 * keys.len());
    }
    peak
}

#[test]
fn temperature_is_the_highest_die_reading_in_tenths_on_every_known_chip() {
    for chip in CHIPS {
        for hot in 0..chip.die_sensors().len() {
            let peak = hottest(chip, |n| Some(if n == hot { 71.26 } else { 40.0 }));
            assert_eq!(peak, Ok(71.3));
        }
        assert_eq!(hottest(chip, |_| Some(0.1)), Ok(0.1));
        assert_eq!(hottest(chip, |_| Some(200.0)), Ok(200.0));
    }
}

#[test]
fn a_block_that_is_switched_off_is_skipped_but_never_becomes_a_reading() {
    for chip in CHIPS {
        let only = |on| hottest(chip, |n| Some(if n == on { 33.5 } else { 0.0 }));
        assert_eq!(only(0), Ok(33.5));
        assert_eq!(only(chip.die_sensors().len() - 1), Ok(33.5));
        assert_eq!(hottest(chip, |_| Some(0.0)), Err(Reason::READ_FAILED));
    }
}

#[test]
fn one_missing_or_impossible_sensor_discards_the_temperature() {
    let invalid = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -2.75,
        0.05,
        200.5,
    ];
    for chip in CHIPS {
        for bad in 0..chip.die_sensors().len() {
            let with = |value| hottest(chip, |n| if n == bad { value } else { Some(90.0) });
            assert_eq!(with(None), Err(Reason::INCOMPLETE));
            for value in invalid {
                assert_eq!(with(Some(value)), Err(Reason::OUT_OF_RANGE));
            }
        }
    }
}

#[test]
fn die_sensors_are_exactly_the_checked_plain_keys() {
    // Written out again on purpose. The key after each of these holds the same
    // reading plus a margin, so a slip of one letter gives a believable value
    // that is several degrees too high.
    for (chip, checked) in [
        (Chip::M1, "Tp 2a 3a 4a 5a 7a 8a 9a  Te 0a 3a  Th 1a  Ts 1a"),
        (
            Chip::M2,
            "Tp 00 04 08 0C 0a 0e 0i 0m 0q  Te 04  Tg 0e 0m 0q",
        ),
        (
            Chip::M3,
            "Tp 00 04 08 0C 0G 0K 0O 0S 0W 0a 0e 0i 0m 0q 0u 0y 12 16  Te 04 0K  \
             Tg 0C 0O 0W 0a 0i 0u",
        ),
        (
            Chip::M4,
            "Tp 00 04 08 0C 0U 0X 0a 0d 1A 1E 1Q  Te 04 08 0G 0R  \
             Tg 0C 0G 0K 0O 0U 0X 0d 0j 0m",
        ),
    ] {
        let mut kind = "";
        let mut expected = Vec::new();
        for word in checked.split_whitespace() {
            if word.starts_with('T') {
                kind = word;
            } else {
                expected.push(format!("{kind}{word}"));
            }
        }
        let sensors = chip.die_sensors();
        let actual: Vec<_> = sensors
            .iter()
            .map(|key| key.escape_ascii().to_string())
            .collect();
        assert_eq!(actual, expected, "{chip:?}");
        let mut none = |_: &Message, _: &mut Message| panic!("unexpected request");
        let read = Field::Die(chip, sensors.len()).read(&mut none);
        assert_eq!(read, Err(Missing::Failed));
    }
}

#[test]
fn only_chips_with_known_sensors_have_a_temperature() {
    for (name, chip) in [
        ("Apple M1", Chip::M1),
        ("Apple M2", Chip::M2),
        ("Apple M3", Chip::M3),
        ("Apple M4", Chip::M4),
    ] {
        assert_eq!(Chip::known(Some(name)), Some(Ok(chip)));
    }
    // A newer chip, longer names, a virtual machine and another vendor.
    for name in [
        "Apple M5",
        "Apple M1 Pro",
        "Apple M4 Max",
        "Apple M1 (Virtual)",
        "Apple",
        "Example",
    ] {
        assert_eq!(Chip::known(Some(name)), None);
    }
    // A failed read says nothing about the chip.
    assert_eq!(Chip::known(None), Some(Err(Reason::READ_FAILED)));
}

#[test]
fn system_power_is_one_positive_reading_in_milliwatts() {
    let watts = |value| serve(&[(*b"PSTR", value)], system_watts);
    assert_eq!(watts(Some(18.4567)), (Ok(18.457), 2));
    assert_eq!(watts(Some(0.01)).0, Ok(0.01));
    assert_eq!(watts(Some(2000.0)).0, Ok(2000.0));
    assert_eq!(watts(None), (Err(Reason::READ_FAILED), 1));
    for bad in [f32::NAN, f32::INFINITY, -1.0, 0.0, 0.001, 2000.1] {
        assert_eq!(watts(Some(bad)).0, Err(Reason::OUT_OF_RANGE));
    }
}

use super::*;
use std::mem::align_of;

// Check every request byte against an independent script of the permitted
// conversation, including padding. No real IOKit connection is needed.
fn simulate(
    fans: &[(f32, f32)],
    mut reply: impl FnMut(usize, &mut [u8; 80]) -> Option<usize>,
) -> Option<u64> {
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
    if peak.is_some() {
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
        assert!(
            field
                .read(&mut |_, _| panic!("unexpected request"))
                .is_none()
        );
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
fn every_transport_and_status_error_discards_the_whole_set() {
    let request = Message([0; 80]);
    assert!(request.send(&mut |_, _| Some(80)).is_none());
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
            assert_eq!(
                simulate(&fans, |i, bytes| {
                    if i == bad {
                        bytes[offset] ^= 0xff;
                    }
                    Some(80)
                }),
                None
            );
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

use super::*;
use std::cell::RefCell;
use std::ptr::dangling_mut;

#[derive(Default)]
struct Fake {
    counts: [u32; 2],
    count_calls: usize,
    calls: Vec<&'static str>,
    fail: &'static str,
    wrong_input: bool,
}

thread_local! {
    static DRIVER: RefCell<Fake> = RefCell::default();
}

fn call(name: &'static str) -> Status {
    DRIVER.with_borrow_mut(|driver| {
        driver.calls.push(name);
        if driver.fail == name { 15 } else { SUCCESS }
    })
}

extern "C" fn init() -> Status {
    call("init")
}
extern "C" fn shutdown() -> Status {
    call("shutdown")
}

unsafe extern "C" fn count(out: *mut u32) -> Status {
    DRIVER.with_borrow_mut(|driver| {
        unsafe { *out = driver.counts.get(driver.count_calls).copied().unwrap_or(0) };
        driver.count_calls += 1;
    });
    call("count")
}

unsafe extern "C" fn handle(index: u32, out: *mut Device) -> Status {
    DRIVER.with_borrow_mut(|driver| {
        driver.wrong_input |= index != 0;
        if driver.fail != "null" {
            unsafe { *out = dangling_mut() };
        }
    });
    call("handle")
}

unsafe extern "C" fn temperature(device: Device, out: *mut Temperature) -> Status {
    let data = unsafe { &mut *out };
    DRIVER.with_borrow_mut(|driver| {
        driver.wrong_input |=
            device != dangling_mut() || data.version != 0x0100_000c || data.sensor != 0;
        data.degrees = 47;
        if driver.fail == "version" {
            data.version = 0;
        }
    });
    call("temperature")
}

unsafe extern "C" fn legacy(device: Device, sensor: i32, out: *mut u32) -> Status {
    if device != dangling_mut() || sensor != 0 {
        return 2;
    }
    unsafe { *out = 41 };
    call("legacy")
}

unsafe extern "C" fn power(device: Device, out: *mut u32) -> Status {
    if device != dangling_mut() {
        return 2;
    }
    unsafe { *out = 12_345 };
    let status = call("power");
    DRIVER.with_borrow(|driver| {
        if driver.fail == "unsupported" {
            3
        } else {
            status
        }
    })
}

fn resolve(missing: &[&CStr]) -> Option<Api> {
    // SAFETY: these test exports have the same ABI as the driver. No DLLs.
    unsafe {
        Api::resolve(|name| {
            if missing.contains(&name) {
                return None;
            }
            Some(match name.to_bytes() {
                b"nvmlInit_v2" => init as *mut c_void,
                b"nvmlShutdown" => shutdown as *mut c_void,
                b"nvmlDeviceGetCount_v2" => count as *mut c_void,
                b"nvmlDeviceGetHandleByIndex_v2" => handle as *mut c_void,
                b"nvmlDeviceGetTemperatureV" => temperature as *mut c_void,
                b"nvmlDeviceGetTemperature" => legacy as *mut c_void,
                b"nvmlDeviceGetPowerUsage" => power as *mut c_void,
                _ => panic!("unexpected driver export"),
            })
        })
    }
}

fn run(
    api: &Api,
    counts: [u32; 2],
    fail: &'static str,
) -> (Result<Readings, Reason>, Vec<&'static str>) {
    DRIVER.set(Fake {
        counts,
        fail,
        ..Fake::default()
    });
    let result = api.collect();
    let state = DRIVER.take();
    assert!(!state.wrong_input);
    (result, state.calls)
}

#[test]
fn only_one_device_and_one_pair_of_timed_calls() {
    let (result, calls) = run(&resolve(&[]).unwrap(), [1, 1], "");
    assert_eq!(
        calls,
        [
            "init",
            "count",
            "handle",
            "temperature",
            "power",
            "count",
            "shutdown"
        ]
    );
    let readings = result.unwrap();
    assert!(matches!(
        readings.temperature,
        Reading::Measured { raw: 47, .. }
    ));
    assert!(matches!(
        readings.power,
        Reading::Measured { raw: 12_345, .. }
    ));
}

#[test]
fn ambiguous_or_changed_inventory_cannot_supply_values() {
    let api = resolve(&[]).unwrap();
    for counts in [[0, 0], [2, 2], [u32::MAX, 1], [1, 0], [1, 2]] {
        let (result, calls) = run(&api, counts, "");
        assert_eq!(result, Err(Reason::DeviceScope));
        if counts[0] != 1 {
            assert_eq!(calls, ["init", "count", "shutdown"]);
        }
        assert_eq!(calls.last(), Some(&"shutdown"));
    }
}

#[test]
fn errors_never_retry_or_leave_a_partial_device() {
    let api = resolve(&[]).unwrap();
    for fail in [
        "init",
        "count",
        "handle",
        "null",
        "temperature",
        "power",
        "shutdown",
    ] {
        let (result, calls) = run(&api, [1, 1], fail);
        assert_eq!(result, Err(Reason::DriverError));
        assert_eq!(
            calls.iter().filter(|&&f| f == "shutdown").count(),
            usize::from(fail != "init")
        );
        assert!(!calls.contains(&"legacy"));
        assert_eq!(
            calls.contains(&"power"),
            matches!(fail, "power" | "shutdown")
        );
    }
}

#[test]
fn missing_exports_and_sensor_failures() {
    for required in [
        c"nvmlInit_v2",
        c"nvmlShutdown",
        c"nvmlDeviceGetCount_v2",
        c"nvmlDeviceGetHandleByIndex_v2",
    ] {
        assert!(resolve(&[required]).is_none());
    }
    let mut api = resolve(&[c"nvmlDeviceGetTemperatureV"]).unwrap();
    let result = run(&api, [1, 1], "unsupported").0.unwrap();
    assert!(matches!(
        result.temperature,
        Reading::Measured { raw: 41, .. }
    ));
    assert_eq!(
        result.power,
        Reading::Unavailable(Reason::SensorUnavailable)
    );
    api.legacy = None;
    let result = run(&api, [1, 1], "").0.unwrap();
    assert_eq!(
        result.temperature,
        Reading::Unavailable(Reason::SensorUnavailable)
    );
    assert!(matches!(result.power, Reading::Measured { .. }));
    api.power = None;
    assert_eq!(
        run(&api, [1, 1], ""),
        (Err(Reason::SensorUnavailable), vec![])
    );
}

#[test]
fn corrupt_sensor_version_is_never_a_temperature() {
    let result = run(&resolve(&[]).unwrap(), [1, 1], "version").0.unwrap();
    let report = t3th3r_proto::nvidia::report(1, result);
    assert_eq!(
        report["metrics"]["temperature"]["reason"],
        "invalid_reading"
    );
}

#[test]
fn retrieval_timestamps_require_consistent_bounded_clocks() {
    let start = UNIX_EPOCH + Duration::from_secs(1);
    let ms = Duration::from_millis;
    assert_eq!(timestamp(start, start + ms(10), ms(10)), Some(1005));
    for (wall, mono) in [(101, 101), (1, 101), (100, 20), (1, 90)] {
        assert!(timestamp(start, start + ms(wall), ms(mono)).is_none());
    }
    assert!(timestamp(start, start - ms(1), ms(1)).is_none());
    assert!(timestamp(UNIX_EPOCH, UNIX_EPOCH, ms(0)).is_none());
}

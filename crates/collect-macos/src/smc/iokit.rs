//! One short-lived read session with exactly one AppleSMC keys endpoint.

use super::{Chip, Exchange, Message, hottest_die, maximum_rpm, system_watts};
use crate::native::{continuous_time, cpu_name};
use libc::{c_char, c_void, kern_return_t, mach_port_t};
use std::mem::size_of;
use std::time::Duration;
use t3th3r_proto::v2::{Reason, unix_ms};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(
        main: mach_port_t,
        matching: *mut c_void,
        iterator: *mut mach_port_t,
    ) -> kern_return_t;
    fn IOIteratorNext(iterator: mach_port_t) -> mach_port_t;
    fn IOIteratorIsValid(iterator: mach_port_t) -> libc::boolean_t;
    fn IOObjectRelease(object: mach_port_t) -> kern_return_t;
    fn IORegistryEntryGetName(entry: mach_port_t, name: *mut c_char) -> kern_return_t;
    fn IOServiceOpen(
        service: mach_port_t,
        task: mach_port_t,
        kind: u32,
        connection: *mut mach_port_t,
    ) -> kern_return_t;
    fn IOServiceClose(connection: mach_port_t) -> kern_return_t;
    fn IOConnectCallStructMethod(
        connection: mach_port_t,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> kern_return_t;
}

struct Object(mach_port_t);
struct Connection(mach_port_t);

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: Each iterator and each service is owned exactly once.
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: An open connection requires IOServiceClose, not IOObjectRelease.
        unsafe { IOServiceClose(self.0) };
    }
}

fn unique<T>(entries: impl Iterator<Item = Option<(T, bool)>>) -> Option<T> {
    let mut found = None;
    for (index, entry) in entries.enumerate() {
        let (service, matches) = entry?;
        if index >= 8 || (matches && found.replace(service).is_some()) {
            return None;
        }
    }
    found
}

fn endpoint() -> Option<Object> {
    // SAFETY: GetMatchingServices consumes the non-null matching dictionary
    // even on failure. The default IOKit main port is MACH_PORT_NULL.
    let mut port = 0;
    unsafe {
        let matching = IOServiceMatching(c"AppleSMC".as_ptr());
        if matching.is_null()
            || IOServiceGetMatchingServices(0, matching, &mut port) != 0
            || port == 0
        {
            return None;
        }
    }
    let iterator = Object(port);
    // Look only within the AppleSMC service class.
    let services = std::iter::from_fn(|| {
        // SAFETY: The iterator remains live. Each returned service is owned.
        let port = unsafe { IOIteratorNext(iterator.0) };
        (port != 0).then(|| Object(port))
    });
    let selected = unique(services.map(|service| {
        let mut name = [0xff_u8; 128];
        // SAFETY: io_name_t is exactly 128 chars in the SDK.
        if unsafe { IORegistryEntryGetName(service.0, name.as_mut_ptr().cast()) } != 0 {
            return None;
        }
        let end = name.iter().position(|&byte| byte == 0)?;
        Some((service, &name[..end] == b"AppleSMCKeysEndpoint"))
    }))?;
    // SAFETY: Require exhaustion of a still-valid iterator. Otherwise a
    // partial result could look like a unique match.
    (unsafe { IOIteratorIsValid(iterator.0) } != 0).then_some(selected)
}

impl Connection {
    fn open() -> Option<Self> {
        let service = endpoint()?;
        let mut port = 0;
        // SAFETY: The selected service and current task are live. Type 0
        // returns a new connection on success.
        let result =
            unsafe { IOServiceOpen(service.0, crate::native::current_task(), 0, &mut port) };
        (result == 0 && port != 0).then(|| Self(port))
    }

    fn exchange(&self, request: &Message, reply: &mut Message) -> Option<usize> {
        let mut size = size_of::<Message>();
        // SAFETY: Selector 2 uses two distinct, aligned 80-byte messages.
        // The last argument points to the in/out size_t, in bytes.
        let result = unsafe {
            IOConnectCallStructMethod(
                self.0,
                2,
                std::ptr::from_ref(request).cast(),
                size,
                std::ptr::from_mut(reply).cast(),
                &mut size,
            )
        };
        (result == 0).then_some(size)
    }
}

fn bounded_pass<T>(
    clock: impl Fn() -> Option<Duration>,
    read: impl FnOnce(&dyn Fn() -> bool) -> Option<T>,
) -> Option<(T, u64)> {
    let start = clock()?;
    let in_time = || {
        clock()
            .and_then(|end| end.checked_sub(start))
            .is_some_and(|elapsed| elapsed <= Duration::from_millis(100))
    };
    let value = read(&in_time)?;
    // Include the final read, close and point timestamp in the freshness check.
    let at = unix_ms();
    (at > 0 && in_time()).then_some((value, at))
}

// Every reading opens its own connection and has its own time limit, so one
// that fails or runs late leaves the others alone.
fn session<T>(
    read: impl FnOnce(&mut Exchange<'_>) -> Result<T, Reason>,
) -> Result<(T, u64), Reason> {
    let (result, at) = bounded_pass(continuous_time, |in_time| {
        let connection = Connection::open()?;
        Some(read(&mut |input, output| {
            if !in_time() {
                return None;
            }
            connection.exchange(input, output)
        }))
    })
    .ok_or(Reason::READ_FAILED)?;
    Ok((result?, at))
}

/// None on a Mac without a fan.
pub(crate) fn fan_speed() -> Option<Result<(u64, u64), Reason>> {
    session(maximum_rpm)
        .map(|(rpm, at)| Some((rpm?, at)))
        .transpose()
}

pub(crate) fn system_power() -> Result<(f64, u64), Reason> {
    session(system_watts)
}

/// None on a chip whose sensors are not known.
pub(crate) fn temperature() -> Option<Result<(f64, u64), Reason>> {
    let chip = Chip::known(cpu_name().as_deref())?;
    Some(chip.and_then(|chip| session(|exchange| hottest_die(chip, exchange))))
}

#[test]
fn rejects_sleep_and_slow_finishes_including_the_last_call() {
    use std::cell::Cell;
    let start = Duration::from_secs(2);
    let deadline = start + Duration::from_millis(100);
    for end in [
        Some(deadline),
        Some(deadline + Duration::from_nanos(1)),
        Some(start + Duration::from_secs(60)),
        Some(Duration::ZERO),
        None,
    ] {
        let clock = Cell::new(Some(start));
        let result = bounded_pass(
            || clock.get(),
            |in_time| {
                assert!(in_time());
                clock.set(end);
                Some(1234)
            },
        );
        assert_eq!(
            result.map(|(rpm, _)| rpm),
            (end == Some(deadline)).then_some(1234)
        );
    }
    assert!(bounded_pass::<u64>(|| None, |_| panic!("clock unavailable")).is_none());
}

#[test]
fn endpoint_requires_a_unique_match_in_a_complete_bounded_list() {
    let other = Some((0, false));
    let key = Some((1, true));
    assert_eq!(unique([other, key, other].into_iter()), Some(1));
    assert_eq!(unique([other].into_iter()), None);
    assert_eq!(unique([key, key].into_iter()), None);
    assert_eq!(unique([key, None].into_iter()), None);
    assert_eq!(unique(std::iter::once(key).chain([other; 8])), None);
}

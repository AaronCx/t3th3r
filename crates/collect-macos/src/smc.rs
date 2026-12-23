//! A closed subset of the Apple Silicon SMC interface. The only requests are
//! metadata and data reads for the fan count, actual RPM and rated maximum, for
//! total system power, and for a fixed list of die sensors per chip.
//! The private 80-byte protocol is separate from IOKit's public transport.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod iokit;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) use iokit::{fan_speed, system_power, temperature};

use std::mem::size_of;
use t3th3r_proto::v2::Reason;

const INFO: u8 = 9;
const READ: u8 = 5;
const DATA: usize = 48;
/// The result for a key that does not exist, kSMCKeyNotFound in
/// https://github.com/beltex/SMCKit/blob/master/SMCKit/SMC.swift
const NOT_FOUND: u8 = 132;

// Field offsets in the AppleSMCKeysEndpoint message. Include *all* padding
// in the backing array so no process memory can leak through a request.
#[repr(C, align(4))]
struct Message([u8; 80]);

type Exchange<'a> = dyn FnMut(&Message, &mut Message) -> Option<usize> + 'a;

/// Why a key gave no value.
#[derive(Debug, PartialEq)]
enum Missing {
    /// The controller says that it has no such key.
    NoKey,
    Failed,
}

impl Message {
    fn send(&self, exchange: &mut Exchange<'_>) -> Result<Self, Missing> {
        // An unwritten reply must not look like a successful zero-RPM read.
        let mut reply = Self([0xff; 80]);
        let size = exchange(self, &mut reply).ok_or(Missing::Failed)?;
        // This layout returns no echoed key or command. Result and status
        // must both indicate success, in addition to transport success.
        if size != size_of::<Self>() || reply.0[..4] != [0; 4] || reply.0[41..43] != [0; 2] {
            return Err(Missing::Failed);
        }
        match reply.0[40] {
            0 => Ok(reply),
            // Only the metadata request asks whether a key exists.
            NOT_FOUND if self.0[42] == INFO => Err(Missing::NoKey),
            _ => Err(Missing::Failed),
        }
    }
}

/// The chips whose die sensors are known. The names differ on every chip, and
/// the same name can mean something else on the next one. So a chip that is not
/// listed here has no temperature, instead of a wrong one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Chip {
    M1,
    M2,
    M3,
    M4,
}

impl Chip {
    /// Match the whole name. Longer names, such as the Pro and Max chips, have
    /// other sensors. A name that could not be read says nothing about the chip.
    fn known(name: Option<&str>) -> Option<Result<Self, Reason>> {
        match name {
            Some("Apple M1") => Some(Ok(Self::M1)),
            Some("Apple M2") => Some(Ok(Self::M2)),
            Some("Apple M3") => Some(Ok(Self::M3)),
            Some("Apple M4") => Some(Ok(Self::M4)),
            Some(_) => None,
            None => Some(Err(Reason::READ_FAILED)),
        }
    }

    /// The plain readings of the CPU (Tp, Te) and GPU (Tg, on M1 Th1 and Ts1)
    /// die sensors. The controller lists each sensor several times. On M1 the
    /// letters are a, b, x and z: b is a plus a fixed margin, x is the peak and
    /// z is x plus a margin. Later chips use three names in a row, for a, b and
    /// z. TCMz, which other tools show as the CPU temperature, is the highest z
    /// and read 10 to 25 degrees higher on an M4.
    /// Names: https://github.com/dkorunic/iSMC/blob/master/src/temp.txt
    fn die_sensors(self) -> &'static [&'static [u8; 4]] {
        match self {
            Self::M1 => &[
                b"Tp2a", b"Tp3a", b"Tp4a", b"Tp5a", b"Tp7a", b"Tp8a", b"Tp9a", b"Te0a", b"Te3a",
                b"Th1a", b"Ts1a",
            ],
            Self::M2 => &[
                b"Tp00", b"Tp04", b"Tp08", b"Tp0C", b"Tp0a", b"Tp0e", b"Tp0i", b"Tp0m", b"Tp0q",
                b"Te04", b"Tg0e", b"Tg0m", b"Tg0q",
            ],
            Self::M3 => &[
                b"Tp00", b"Tp04", b"Tp08", b"Tp0C", b"Tp0G", b"Tp0K", b"Tp0O", b"Tp0S", b"Tp0W",
                b"Tp0a", b"Tp0e", b"Tp0i", b"Tp0m", b"Tp0q", b"Tp0u", b"Tp0y", b"Tp12", b"Tp16",
                b"Te04", b"Te0K", b"Tg0C", b"Tg0O", b"Tg0W", b"Tg0a", b"Tg0i", b"Tg0u",
            ],
            Self::M4 => &[
                b"Tp00", b"Tp04", b"Tp08", b"Tp0C", b"Tp0U", b"Tp0X", b"Tp0a", b"Tp0d", b"Tp1A",
                b"Tp1E", b"Tp1Q", b"Te04", b"Te08", b"Te0G", b"Te0R", b"Tg0C", b"Tg0G", b"Tg0K",
                b"Tg0O", b"Tg0U", b"Tg0X", b"Tg0d", b"Tg0j", b"Tg0m",
            ],
        }
    }
}

enum Field {
    Count,
    Actual(u8),
    Maximum(u8),
    SystemPower,
    Die(Chip, usize),
}

impl Field {
    fn read(self, exchange: &mut Exchange<'_>) -> Result<[u8; 4], Missing> {
        let (key, kind, size) = match self {
            Self::Count => (*b"FNum", *b"ui8 ", 1_u32),
            Self::Actual(n @ 0..=9) => ([b'F', b'0' + n, b'A', b'c'], *b"flt ", 4),
            Self::Maximum(n @ 0..=9) => ([b'F', b'0' + n, b'M', b'x'], *b"flt ", 4),
            Self::SystemPower => (*b"PSTR", *b"flt ", 4),
            Self::Die(chip, n) => {
                let key = chip.die_sensors().get(n).ok_or(Missing::Failed)?;
                (**key, *b"flt ", 4)
            }
            _ => return Err(Missing::Failed),
        };

        // FourCCs are big-endian numbers in a little-endian structure.
        let mut request = Message([0; 80]);
        request.0[..4].copy_from_slice(&u32::from_be_bytes(key).to_le_bytes());
        request.0[42] = INFO;
        let info = request.send(exchange)?;
        if info.0[28..32] != size.to_le_bytes()
            || info.0[32..36] != u32::from_be_bytes(kind).to_le_bytes()
        {
            return Err(Missing::Failed);
        }
        // Carry only size, type and attributes. The data reply has no
        // metadata. Reject different layouts instead of guessing a format.
        request.0[28..37].copy_from_slice(&info.0[28..37]);
        request.0[42] = READ;
        let data = request.send(exchange)?;
        if data.0[28..37] != [0; 9] {
            return Err(Missing::Failed);
        }
        data.0[DATA..DATA + 4]
            .try_into()
            .map_err(|_| Missing::Failed)
    }
}

/// None on a Mac without a fan, which has no maximum. Its controller reports
/// zero fans or has no key for the count.
fn maximum_rpm(exchange: &mut Exchange<'_>) -> Result<Option<u64>, Reason> {
    let count = match Field::Count.read(exchange) {
        Ok([0, ..]) | Err(Missing::NoKey) => return Ok(None),
        Ok([count, ..]) => count,
        Err(Missing::Failed) => return Err(Reason::READ_FAILED),
    };
    // One decimal index per fan.
    if count > 10 {
        return Err(Reason::OUT_OF_RANGE);
    }
    let mut peak = 0.0_f32;
    for n in 0..count {
        let mut read = |field: Field| field.read(exchange).map_err(|_| Reason::INCOMPLETE);
        let max = f32::from_le_bytes(read(Field::Maximum(n))?);
        let actual = f32::from_le_bytes(read(Field::Actual(n))?);
        // An outer sanity bound also catches a malformed advertised maximum.
        // The rated maximum is a target that a fan at full speed can overshoot,
        // so leave 10% of headroom.
        // Reject sub-resolution positives rather than manufacture a stop.
        let bound = f32::from(u16::MAX);
        if !(1.0..=bound).contains(&max)
            || (actual != 0.0 && !(0.5..=bound.min(max * 1.1)).contains(&actual))
        {
            return Err(Reason::OUT_OF_RANGE);
        }
        peak = peak.max(actual);
    }
    match Field::Count.read(exchange) {
        Ok([last, ..]) if last == count => Ok(Some(peak.round() as u64)),
        _ => Err(Reason::INCOMPLETE),
    }
}

// Linux names PSTR "Total System Power" on every Apple Silicon Mac:
// arch/arm64/boot/dts/apple/hwmon-common.dtsi. A running Mac always draws
// power, so zero is a failed read. The upper bound is a broad data check.
fn system_watts(exchange: &mut Exchange<'_>) -> Result<f64, Reason> {
    let watts = Field::SystemPower
        .read(exchange)
        .map_err(|_| Reason::READ_FAILED)?;
    let watts = f32::from_le_bytes(watts);
    (0.01..=2000.0)
        .contains(&watts)
        .then(|| (f64::from(watts) * 1000.0).round() / 1000.0)
        .ok_or(Reason::OUT_OF_RANGE)
}

fn hottest_die(chip: Chip, exchange: &mut Exchange<'_>) -> Result<f64, Reason> {
    let mut peak = 0.0_f32;
    for n in 0..chip.die_sensors().len() {
        let sensor = Field::Die(chip, n).read(exchange);
        let celsius = f32::from_le_bytes(sensor.map_err(|_| Reason::INCOMPLETE)?);
        // A sensor reads exactly zero while its part of the chip has no power.
        // Any other value outside the exported range could hide the peak.
        if celsius != 0.0 && !(0.1..=200.0).contains(&celsius) {
            return Err(Reason::OUT_OF_RANGE);
        }
        peak = peak.max(celsius);
    }
    (peak > 0.0)
        .then(|| (f64::from(peak) * 10.0).round() / 10.0)
        .ok_or(Reason::READ_FAILED)
}

#[cfg(test)]
mod tests;

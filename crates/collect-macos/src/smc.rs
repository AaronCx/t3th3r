//! A closed subset of the Apple Silicon SMC interface. The only requests are
//! metadata and data reads for the fan count, actual RPM and rated maximum.
//! The private 80-byte protocol is separate from IOKit's public transport.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod iokit;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) use iokit::fan_speed;

use std::mem::size_of;

const INFO: u8 = 9;
const READ: u8 = 5;
const DATA: usize = 48;

// Field offsets in the AppleSMCKeysEndpoint message. Include *all* padding
// in the backing array so no process memory can leak through a request.
#[repr(C, align(4))]
struct Message([u8; 80]);

type Exchange<'a> = dyn FnMut(&Message, &mut Message) -> Option<usize> + 'a;

impl Message {
    fn send(&self, exchange: &mut Exchange<'_>) -> Option<Self> {
        // An unwritten reply must not look like a successful zero-RPM read.
        let mut reply = Self([0xff; 80]);
        let size = exchange(self, &mut reply)?;
        // This layout returns no echoed key or command. Result and status
        // must both indicate success, in addition to transport success.
        (size == size_of::<Self>() && reply.0[..4] == [0; 4] && reply.0[40..43] == [0; 3])
            .then_some(reply)
    }
}

enum Field {
    Count,
    Actual(u8),
    Maximum(u8),
}

impl Field {
    fn read(self, exchange: &mut Exchange<'_>) -> Option<[u8; 4]> {
        let (key, kind, size) = match self {
            Self::Count => (*b"FNum", *b"ui8 ", 1_u32),
            Self::Actual(n @ 0..=9) => ([b'F', b'0' + n, b'A', b'c'], *b"flt ", 4),
            Self::Maximum(n @ 0..=9) => ([b'F', b'0' + n, b'M', b'x'], *b"flt ", 4),
            _ => return None,
        };

        // FourCCs are big-endian numbers in a little-endian structure.
        let mut request = Message([0; 80]);
        request.0[..4].copy_from_slice(&u32::from_be_bytes(key).to_le_bytes());
        request.0[42] = INFO;
        let info = request.send(exchange)?;
        if info.0[28..32] != size.to_le_bytes()
            || info.0[32..36] != u32::from_be_bytes(kind).to_le_bytes()
        {
            return None;
        }
        // Carry only size, type and attributes. The data reply has no
        // metadata. Reject different layouts instead of guessing a format.
        request.0[28..37].copy_from_slice(&info.0[28..37]);
        request.0[42] = READ;
        let data = request.send(exchange)?;
        if data.0[28..37] != [0; 9] {
            return None;
        }
        data.0[DATA..DATA + 4].try_into().ok()
    }
}

fn maximum_rpm(exchange: &mut Exchange<'_>) -> Option<u64> {
    let count = Field::Count.read(exchange)?[0];
    // No maximum exists on fanless hardware. One decimal index per fan.
    if !(1..=10).contains(&count) {
        return None;
    }
    let mut peak = 0.0_f32;
    for n in 0..count {
        let max = f32::from_le_bytes(Field::Maximum(n).read(exchange)?);
        let actual = f32::from_le_bytes(Field::Actual(n).read(exchange)?);
        // An outer sanity bound also catches a malformed advertised maximum.
        // The rated maximum is a target that a fan at full speed can overshoot,
        // so leave 10% of headroom.
        // Reject sub-resolution positives rather than manufacture a stop.
        let bound = f32::from(u16::MAX);
        if !(1.0..=bound).contains(&max)
            || (actual != 0.0 && !(0.5..=bound.min(max * 1.1)).contains(&actual))
        {
            return None;
        }
        peak = peak.max(actual);
    }
    (Field::Count.read(exchange)?[0] == count).then(|| peak.round() as u64)
}

#[cfg(test)]
mod tests;

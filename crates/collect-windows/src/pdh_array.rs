use std::ops::Range;

const MAX_INSTANCE_NAME_UNITS: usize = 1024;

// PDH stores the instance names after the fixed-size records. The allocation
// may include alignment padding beyond the actual byte count offered to PDH.
pub(super) fn name_bytes<T>(
    supplied: usize,
    returned: usize,
    count: usize,
) -> Option<Range<usize>> {
    let start = count.checked_mul(size_of::<T>())?;
    if count == 0 || returned > supplied || returned.checked_sub(start)? < size_of::<u16>() {
        return None;
    }
    Some(start..returned)
}

pub(super) fn item_name(names: &[u16], name: *const u16) -> Option<String> {
    // Use the reported address only to find a position in the bounded slice.
    let offset = name.addr().checked_sub(names.as_ptr().addr())?;
    if !name.is_aligned() {
        return None;
    }
    let tail = names.get(offset / size_of::<u16>()..)?;
    let end = tail
        .iter()
        .take(MAX_INSTANCE_NAME_UNITS)
        .position(|&unit| unit == 0)?;
    String::from_utf16(&tail[..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returned_bytes_exclude_allocation_padding_and_must_cover_the_records() {
        type Record = [u64; 3];
        assert_eq!(name_bytes::<Record>(54, 52, 2), Some(48..52));
        assert_eq!(name_bytes::<Record>(54, 54, 2), Some(48..54));
        assert_eq!(name_bytes::<Record>(54, 56, 2), None);
        assert_eq!(name_bytes::<Record>(54, 47, 2), None);
        assert_eq!(name_bytes::<Record>(54, 49, 2), None);
        assert_eq!(name_bytes::<Record>(54, 54, 0), None);
        let overflow = usize::MAX / size_of::<Record>() + 1;
        assert_eq!(name_bytes::<Record>(54, 54, overflow), None);
    }

    #[test]
    fn names_can_start_at_the_first_unit_or_end_at_the_last_terminator() {
        let names = [65, 0, 0xd83d, 0xde80, 0];
        let first = names.as_ptr();
        assert_eq!(item_name(&names, first).as_deref(), Some("A"));
        assert_eq!(
            item_name(&names, first.wrapping_add(2)).as_deref(),
            Some("🚀")
        );
    }

    #[test]
    fn name_pointers_must_be_aligned_and_inside_the_name_region() {
        let storage = [0, 65, 0, 0];
        let names = &storage[1..3];
        let first = names.as_ptr();
        for invalid in [
            std::ptr::null(),
            storage.as_ptr(),
            first.wrapping_byte_add(1),
            first.wrapping_add(names.len()),
            first.wrapping_add(names.len() + 1),
        ] {
            assert_eq!(item_name(names, invalid), None);
        }
    }

    #[test]
    fn names_require_valid_utf16_and_a_terminator_within_both_limits() {
        let invalid = [0xd800, 0];
        assert_eq!(item_name(&invalid, invalid.as_ptr()), None);
        let mut names = [65; MAX_INSTANCE_NAME_UNITS + 1];
        names[MAX_INSTANCE_NAME_UNITS] = 0;
        assert_eq!(item_name(&names[..2], names.as_ptr()), None);
        assert_eq!(item_name(&names, names.as_ptr()), None);
        names[MAX_INSTANCE_NAME_UNITS - 1] = 0;
        assert!(item_name(&names, names.as_ptr()).is_some());
    }
}

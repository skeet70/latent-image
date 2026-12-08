pub(crate) fn type_width(value_type: u32, read_defined: impl FnOnce(u32) -> u8) -> u32 {
    if value_type <= 12 {
        u32::from(read_defined(value_type))
    } else {
        1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    Inline { length: u32 },
    External { relative_offset: u32, length: u32, padding: Option<u32>, next_cursor: u32 },
}

pub(crate) fn placement(elements: u32, width: u32, cursor: u32, base: u32, pad: bool) -> Placement {
    let length = elements.wrapping_mul(width);
    if length <= 4 {
        return Placement::Inline { length: 4 };
    }
    let end = cursor.wrapping_add(length);
    let padded = pad && length & 1 != 0;
    Placement::External {
        relative_offset: cursor.wrapping_sub(base),
        length,
        padding: padded.then_some(end),
        next_cursor: end.wrapping_add(u32::from(padded)),
    }
}

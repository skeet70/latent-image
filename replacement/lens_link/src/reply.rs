//! What the first reply to a request says, in the layout its caller reads.

/// A request to the lens, by the number other tasks send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Request(pub(crate) u16);
impl Request {
    pub(crate) const REFRESH: Self = Self(0x7202);
    pub(crate) const FAULTS: Self = Self(0x7217);
    pub(crate) const TONE: Self = Self(0x722b);
    pub(crate) const PICTURE_MODE: Self = Self(0x722d);
}

pub(crate) const FAULTS: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// The caller gets the status alone.
    Nothing,
    Fields([u8; 16]),
    /// Kept for the link's own report of a fault too.
    Faults([u8; FAULTS]),
}

fn flags<const COUNT: usize>(value: u16, bits: [u8; COUNT]) -> [u8; COUNT] { bits.map(|bit| (value >> bit & 1) as u8) }
fn fields<const COUNT: usize>(bytes: [u8; COUNT]) -> Reply {
    let mut fields = [0; 16];
    for (field, byte) in fields.iter_mut().zip(bytes) { *field = byte; }
    Reply::Fields(fields)
}
fn flag_and_half(flag: u16, value: u16) -> Reply {
    let [low, high] = value.to_le_bytes();
    fields([(flag >> 15) as u8, 0, low, high])
}

/// `None` for a number no lens command has: its caller is not called. `value` is the upper half of the reply.
pub(crate) fn read(request: Request, value: u16) -> Option<Reply> {
    let [low, high] = value.to_le_bytes();
    Some(match request.0 {
        0x7209 | 0x7212 => fields(flags(value, [0, 1, 2])),
        0x720c => {
            let [end, moving, second, third, fourth, _, sixth, seventh, eighth, ninth, tenth, eleventh, iris, focus] = flags(value, [15, 14, 13, 12, 10, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
            fields([end, moving, second, third, fourth, high & 3, sixth, seventh, eighth, ninth, tenth, eleventh, iris, focus])
        }
        0x720d | 0x7213 | 0x7216 | 0x7239 | 0x723b..=0x723e | 0x7256 => fields([low, high]),
        0x7214 => fields((value & 0xfff).to_le_bytes()),
        0x720e => flag_and_half(value, value & 0x3fff),
        0x720f => flag_and_half(value, ((value << 1) as i16 >> 1) as u16),
        0x7210 => fields([high >> 7, high & 0x7f, low]),
        0x7211 => fields([low, high >> 7]),
        0x7215 | 0x7238 => fields(flags(value, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15])),
        0x7217 => Reply::Faults(flags(value, [0, 1, 2, 3, 4, 5, 6, 8, 12])),
        0x722e => fields([low, high & 7, high >> 3 & 15, high >> 7]),
        0x723a => {
            let [low, middle] = (value & 0x7fff).to_le_bytes();
            fields([low, middle, high >> 7])
        }
        0x7202..=0x7208 | 0x720a | 0x720b | 0x7218..=0x721a | 0x721d..=0x722d | 0x722f..=0x7237 | 0x723f..=0x7250 | 0x7257..=0x725c => Reply::Nothing,
        _ => return None,
    })
}
